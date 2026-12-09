# CR-053: Rencana fase per aplikasi, pengerjaan per story utuh

Tanggal: 2026-12-07
Versi: 1.0 (final; keputusan user Q53-1 sampai Q53-5 sudah diterapkan, termasuk target Aplikasi Nakes 2027-03-01 `[KEPUTUSAN-1478]`). Menggantikan draf v0.1 (usulan) yang ditulis atas cabang lama.
Penyusun: Claude, persona Project Manager (PMP/PRINCE2) dengan tinjauan Tech Lead (urutan dan dependensi teknis antar-story).
Status: **Diterapkan ke dokumen** (`docs/07-phase-plan.md` v0.6, `docs/STATUS.md` baris Tahap 8, `docs/backlog.md` sel status yang tertinggal). Butir terbuka di §8.
Tingkat ketelitian: T2 (dokumen perencanaan).

**Label sumber.** `[USER]` pernyataan user (dikutip lewat orkestrator atau tercatat di decision log). `[DOK: berkas]` dokumen atau berkas repositori. `[DOK: git]` riwayat cabang `tahap-08-fase-1` (reflog cabang lokal; ujung `ee09732` = `origin/tahap-08-fase-1` saat audit). Hash pada `[DOK: git]` adalah hash commit yang dihasilkan merge atau commit itu. `[DOK: demo]` = `/home/arudev/ruang-sehat/demo/README.md` (di luar repositori). `[KEPUTUSAN-xx]` tercatat di `docs/decision-log.md`. `[KEPUTUSAN-1490]`–`[KEPUTUSAN-1497]` dan `[ASUMSI-CR053-n]` adalah keputusan dan asumsi dokumen ini; didaftarkan orkestrator saat merge (pola `[KEPUTUSAN-1211]` butir 5), isinya di §9. `[TIDAK DIKETAHUI]` masuk §8 atau §10. Angka jam-task adalah **estimasi** (metode `[KEPUTUSAN-178]`, `[KEPUTUSAN-531]`), bukan janji.

**Batas data.** Status diaudit per 2026-12-07 dari:
- reflog `tahap-08-fase-1` (303 entri sampai `ee09732`) dan cabang worktree yang belum di-merge (`f21e18d` "CR-051 P1");
- `docs/backlog.md`, `docs/decision-log.md` (baris KEPUTUSAN-1470–1477 dari merge orkestrator yang sedang berjalan), `docs/03-prd.md`, `docs/fase-1-qa-cr021.md`, `docs/cr/CR-047-bo-korporat-fase-1.md`, `docs/cr/CR-051-peserta-grup-wizard.md`;
- spesifikasi E2E `web/e2e/*.spec.ts` (judul test dan penanda AC);
- catatan build demo `[DOK: demo]`.

---

## 0. Ringkasan

- **Permintaan user:** setiap aplikasi punya fase sendiri, dan task dikerjakan per story utuh agar progres terlihat `[USER]` (§1).
- **Struktur baru:** sembilan jalur, yaitu delapan aplikasi (Situs + CMS, Web Korporat, Backoffice, Aplikasi Pasien, Aplikasi Nakes, Portal Rekanan, Web RME, Partner Integration API) ditambah **Fondasi** bersama. Setiap jalur punya fase berkode (S1, K1–K3, B1–B5, P1–P4, N1–N2, R1, M1–M3, I1–I2) `[KEPUTUSAN-1490]`. Struktur Fase 1/2/3 di phase plan v0.5 tidak berlaku lagi untuk Tahap 8 (riwayatnya tetap).
- **Rilis 2027-03-01** `[KEPUTUSAN-1474]`–`[KEPUTUSAN-1476]`, `[KEPUTUSAN-1478]`: Situs, Web Korporat, Backoffice, Portal Rekanan, Aplikasi Pasien, dan **Aplikasi Nakes** (kedua aplikasi mobile dikerjakan di repositori terpisah; Nakes mulai Januari 2027), dengan **seluruh backend aplikasi mobile siap**. Web RME menyusul kecuali rekanan pertama tidak punya sistem rekam medis. Antrean, home visit, dan produk di luar rilis ini.
- **Konsekuensi `[KEPUTUSAN-1478]`:** backend Nakes yang dibutuhkan untuk memulai layar (realm `nakes`, kontrak `nakes.json`, butir D-09 rencana mobile) harus siap **sebelum 2027-01-01**, di fase Fondasi FD-D1 jalur backend mobile (§4.10, §6.3a).
- **Audit status (definisi ketat §2.2): 5 dari 120 butir Selesai** (audit ulang 2026-12-09 @ `1c60de1`, KEPUTUSAN-1609, hanya Web Korporat dan Backoffice; jalur lain disalin dari audit 2026-12-07): US-1801 (Situs), US-1504 (Fondasi), US-1906, US-1920 (Web Korporat), US-1910 (Backoffice). 34 butir Berjalan (2 siap ditutup), 80 Belum, 1 Dibatalkan (§3, §4). Riwayat audit 2026-12-07 @ `ee09732`: 2 Selesai, 32 Berjalan, 86 Belum. Sel status backlog yang tertinggal dikoreksi dengan bukti (§4.11).
- **Yang sedang dikerjakan (audit 2026-12-09):** Web Korporat tidak punya story aktif tercatat; berikutnya penutupan US-1919, US-1918 AC10, vonis review US-1905. Backoffice: US-1910 Selesai; tidak ada story aktif. (Riwayat audit 2026-12-07: Web Korporat US-1918 P1 backend `f21e18d`; Backoffice berikutnya US-1910.)
- **Gerbang 2027-01-15** tetap untuk alur korporat ujung ke ujung dan Backoffice inti. Bila laju di titik pantau 2026-12-11 di bawah ±20 jam-task per hari, B4 dan B5 pindah ke jadwal rilis aplikasi pasien, tetap sebelum 2027-03-01 `[KEPUTUSAN-1477]`.
- **Risiko utama jadwal:** Aplikasi Nakes hanya punya ±2 bulan (2027-01-01 sampai go-live 2027-03-01; ±6 minggu sampai batas pengajuan toko 2027-02-12) untuk 11 butir, termasuk konsultasi chat dan video. Konsultasi pasien (P2) bergantung padanya: bila Aplikasi Nakes terlambat, layanan konsultasi di aplikasi pasien tidak dapat dibuka pada 1 Maret (§6.5). Kapasitas mobile (siapa membangun, berapa orang) `[TIDAK DIKETAHUI]` (Q53-6).
- **Laporan per jam** memakai x/y per aplikasi. Penghitung "Fase 1 90/104" dihentikan (§7.2, §7.3).

---

## 1. Dasar yang berlaku

| # | Isi | Sumber |
| --- | --- | --- |
| U-1 | "pembagian fase pada runbook ini perlu direvisi. per aplikasi mempunyai fase sendiri², dan pengerjaan tasknya per full story agar progresnya terlihat" | `[USER]` Telegram 2026-12-07 03:04 UTC (diteruskan orkestrator) |
| U-2 | Satu story tuntas (backend, layar, E2E, demo, backlog tercatat) sebelum pindah story; paralel hanya untuk bagian story yang sama | `[USER]` Telegram 2026-12-06 (dicatat orkestrator; belum di `docs/` selain CR ini) |
| U-3 | Demo dibangun ulang setiap story selesai dan lulus uji | `[USER]` 2026-12-06 (dicatat orkestrator); praktik tercatat `[DOK: demo]` build 80cfefb, 951f8b8, baa6c60, ee09732 |
| Q53-1 | Go-live 2027-03-01 = web (Situs, Web Korporat, Backoffice) + aplikasi pasien (dikerjakan terpisah); seluruh backend aplikasi mobile harus siap | `[KEPUTUSAN-1474]` (`[USER]` 2026-12-07 03:30 UTC) |
| Q53-2 | Portal Rekanan masuk rilis 2027-03-01; Web RME menyusul, kecuali rekanan pertama (PT-05) tidak punya sistem rekam medis sendiri | `[KEPUTUSAN-1475]` (`[USER]` 03:31 UTC "B") |
| Q53-3 | Antrean real-time, home visit, dan pembelian produk tidak masuk rilis 2027-03-01 | `[KEPUTUSAN-1476]` (`[USER]` 03:33 UTC "A") |
| Q53-4 | Laju 2026-12-11 di bawah ±20/hari: gerbang 2027-01-15 tetap untuk alur korporat + Backoffice inti; B4/B5 pindah ke jadwal aplikasi pasien | `[KEPUTUSAN-1477]` (`[USER]` 03:34 UTC "B") |
| Q53-5a | "untuk aplikasi nakes kita mulai januari 2027" (koreksi atas jawaban "A" pukul 03:45) | `[USER]` Telegram 2026-12-07 03:50 UTC (diteruskan orkestrator) |
| Q53-5b | "tetap 1 Maret": Aplikasi Nakes mulai Januari 2027 dan target go-live tetap 2027-03-01 bersama aplikasi pasien | `[KEPUTUSAN-1478]` (`[USER]` Telegram 2026-12-07 04:04 UTC; baris decision log ditambahkan orkestrator) |
| D-1 | Gerbang Backoffice + Web Korporat 2027-01-15; set prioritas 2026-12-15 | `[KEPUTUSAN-540]`, `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §17 |
| D-2 | CR-051 dikerjakan sesudah US-1909 dan sebelum US-1910 | `[KEPUTUSAN-1411]` |
| D-3 | Aplikasi mobile di repositori terpisah; kontrak antar-repositori `openapi/` | `[DOK: backlog.md]` CR-019 |
| D-4 | ~~CR-052 (MFA backoffice lewat kode WhatsApp) sesudah CR-051~~ DIBATALKAN 2026-12-08, backoffice tetap TOTP | `[KEPUTUSAN-1472]` → `[KEPUTUSAN-1559]` |
| D-5 | Calon CR-054: menu Profil Perusahaan dan peran Super Admin HR | `[KEPUTUSAN-1473]` |
| D-6 | Beranda perusahaan Aktif menjadi dasbor (di luar estimasi CR-051) | `[KEPUTUSAN-1439]` |
| D-7 | Gambar paket katalog diunggah Super Admin per jenis layanan di backoffice | `[KEPUTUSAN-1471]` |

---

## 2. Definisi

### 2.1 Jalur `[KEPUTUSAN-1490]`

| Kode | Jalur | Pengguna | Rilis 2027-03-01 | Dasar |
| --- | --- | --- | --- | --- |
| S | Situs + CMS (`web/situs`; penyunting di backoffice) | Pengunjung, admin Konten | Ya | `[DOK: 03-prd.md]` EP-18; `[KEPUTUSAN-1474]` |
| K | Web Korporat (`web/korporat`) | HR perusahaan | Ya | EP-19; ADR-027, ADR-028; `[KEPUTUSAN-1474]` |
| B | Backoffice (`web/backoffice`) | Admin Ruang Sehat | Ya (B4/B5 dapat bergeser, tetap sebelum 1 Maret) | `[DOK: 04-arsitektur.md]` §3; `[KEPUTUSAN-1477]` |
| P | Aplikasi Pasien (Flutter, repositori terpisah) | Pasien, peserta korporat | Ya; backend di repositori ini wajib siap | CR-019; `[KEPUTUSAN-1474]` |
| N | Aplikasi Nakes (Flutter, repositori terpisah) | Tenaga kesehatan | Ya (layar mulai Januari 2027; backend siap sebelum 2027-01-01) | Q53-5a; `[KEPUTUSAN-1478]` |
| R | Portal Rekanan (web) | Admin klinik, lab, outlet | Ya | `[KEPUTUSAN-1475]` |
| M | Web RME (+ backend RME) | Staf fasyankes | Menyusul, kecuali PT-05 tanpa sistem rekam medis | `[KEPUTUSAN-1475]` |
| I | Partner Integration API (tanpa layar) | Sistem rekanan | Ya sebatas yang dibutuhkan K3, P3, R (§6.5) | ADR-014 |
| F | Fondasi bersama (enabler, audit, uang, notifikasi, infrastruktur) | Semua jalur | Ya | `[DOK: backlog.md]` EN-01–EN-27, UI-01–UI-05 |

### 2.2 Story utuh dan arti "Selesai" `[KEPUTUSAN-1492]`

Sebuah butir berstatus **Selesai** bila semua syarat terpenuhi:
1. Backend di-merge ke `tahap-08-fase-1` (hook commit/merge menjalankan `scripts/verify.sh`, jadi merge yang ada = hijau) dan review sesuai Definition of Done backlog (minimal `code-reviewer`).
2. Layar di aplikasi pemilik butir selesai.
3. Ada uji E2E dari sisi pengguna: Playwright untuk web (`web/e2e/`); untuk mobile, uji di repositori mobile ditambah uji tingkat API di repositori ini.
4. Demo dibangun ulang dengan butir itu (U-3).
5. Status di `docs/backlog.md` tercatat Selesai dengan hash commit (anti-halu §5).

Butir **tanpa layar** (aktor sistem atau Auditor tanpa antarmuka): syarat 2 dan 4 tidak berlaku, dan syarat 3 dipenuhi test integrasi terhadap komponen nyata (database efemeral, Keycloak, HTTP) yang membuktikan setiap AC.

**AC bertahap** `[KEPUTUSAN-179]` hanya boleh untuk AC yang menunggu jawaban bisnis (PT-xx, L-xx, `[TIDAK DIKETAHUI]`) atau bergantung pada butir di fase aplikasi lain, dan ditulis eksplisit. AC yang tertunda karena alasan teknis (tech debt, test belum ada) membuat butir tetap **Berjalan**.

**Status:** Selesai, Berjalan, atau Belum. "Terblokir" ditulis Belum dengan nama gerbangnya. **Siap ditutup** adalah keterangan di dalam Berjalan: kode, E2E, dan demo ada; yang kurang hanya catatan penutupan (mis. hasil review) atau satu test kecil.

### 2.3 Kepemilikan dan penghitungan `[KEPUTUSAN-1490]` `[KEPUTUSAN-1491]`

- Butir dihitung di jalur aktor utamanya (kalimat "Sebagai …" di PRD §5). Aktor sistem → F atau I.
- Backend boleh dibangun lebih awal sebagai prasyarat (pola `[KEPUTUSAN-533]`); butir baru Selesai saat layar dan E2E di aplikasi pemiliknya selesai.
- Enam story lintas aplikasi dipecah per bagian (+10 butir): US-103 (pasien, admin, nakes), US-110 (pasien, nakes, backoffice, portal, RME), US-305 dan US-306 (pasien, nakes), US-1003 (nakes, admin), US-1908 (HR, peserta).
- Empat keputusan user yang belum punya nomor story dihitung sebagai butir agar terlihat di progres: CR-052, CR-054, Beranda dasbor (`[KEPUTUSAN-1439]`), gambar paket per jenis layanan (`[KEPUTUSAN-1471]`). Nomor story diberi saat dirinci.
- Rekonsiliasi: backlog memuat **120 story** (EP-01 10, EP-02 8, EP-03 11, EP-04 6, EP-05 4, EP-06 2, EP-07 6, EP-08 12, EP-09 2, EP-10 3, EP-11 4, EP-12 3, EP-13 10, EP-14 6, EP-15 4, EP-16 6, EP-17 1, EP-18 2, EP-19 20) `[DOK: backlog.md]`. Dikurangi 1 Won't (US-102) dan 13 di luar rilis (US-405, US-1305, US-501–US-504, US-1308, US-701–US-706; `[KEPUTUSAN-1476]`) = 106; ditambah 10 bagian dan 4 butir keputusan = **120 butir**. (Draf v0.1 menulis 119 story dan 115 butir karena US-404 terlewat; dikoreksi di sini.)

---

## 3. Status per aplikasi (audit 2026-12-09 untuk K dan B; jalur lain disalin dari audit 2026-12-07)

| Jalur | Butir | Selesai | Berjalan (siap ditutup) | Belum | Butir yang sedang dikerjakan / berikutnya |
| --- | --- | --- | --- | --- | --- |
| S Situs + CMS | 3 | 1 | 2 (0) | 0 | Berikutnya: penutupan US-1802 dan US-1101 (sisa test dan renderer pratinjau, §4.1) |
| K Web Korporat | 15 | 2 | 9 (2) | 4 | Selesai US-1906, US-1920. Tidak ada story aktif tercatat; berikutnya US-1919 penutupan, US-1918 AC10, US-1905 vonis review (audit 2026-12-09; riwayat 2026-12-07: 0/15, sedang US-1918 P1) |
| B Backoffice | 28 | 1 | 11 (0) | 16 (termasuk 1 Dibatalkan = CR-052) | Selesai US-1910. Tidak ada story aktif; CR-052 dibatalkan (`[KEPUTUSAN-1559]`). Tanpa CR-052: 1/27 (audit 2026-12-09; riwayat 2026-12-07: 0/28) |
| P Aplikasi Pasien | 38 | 0 | 9 (0) | 29 | Backend P1 sebagian besar ada; layar menunggu repositori mobile (mulai 2026-12-07 oleh mobile developer terpisah `[KEPUTUSAN-1488]`) |
| N Aplikasi Nakes | 11 | 0 | 0 | 11 | Layar mulai Januari 2027 `[USER]` Q53-5a, target 2027-03-01 `[KEPUTUSAN-1478]`; prasyarat FD-D1 (realm `nakes`, `nakes.json`, D-09) sebelum 2027-01-01 |
| R Portal Rekanan | 5 | 0 | 0 | 5 | Prasyarat EN-20 (FD-D2) dan US-206 (B4) |
| M Web RME (menyusul) | 9 | 0 | 0 | 9 | Bersyarat PT-05 `[KEPUTUSAN-1475]` |
| I Partner Integration API | 6 | 0 | 0 | 6 | US-1401, US-901 (prasyarat K3 dan P3) |
| F Fondasi | 5 | 1 | 3 (0) | 1 | US-803 irisan 3–5 (diparkir, prasyarat US-1910) |
| **Total** | **120** | **5** | **34 (2)** | **81 (termasuk 1 Dibatalkan)** | |

Dalam rilis 2027-03-01 (S, K, B, P, N, R, I, F = 111 butir): 5 Selesai. Di luar (bersyarat): M 9.

---

## 4. Audit status per butir (§ audit)

Kolom "Bukti" menyebut hash `[DOK: git]`, berkas E2E, dan build demo. "Sisa" adalah alasan butir belum Selesai. Fase Fondasi (enabler) di §4.10.

### 4.1 S Situs + CMS — fase S1 "Situs dan konten"

| Butir | Status | Bukti | Sisa |
| --- | --- | --- | --- |
| US-1801 Halaman company profile publik | **Selesai** | Backend konten publik `a2cd966` (F1-T91–T94, F1-T111, review keamanan LULUS); halaman situs dari CMS `4507153` (F1-T96/T97, review keamanan LULUS); kerangka `ee51560` (F1-T89). E2E `web/e2e/korporat-cr021.spec.ts` E2E-1 (AC1, AC3, AC5), merge `06f0d30` (F1-T110). AC2, AC6, AC7 diuji unit/komponen `[DOK: fase-1-qa-cr021.md]` §3.2. Demo: situs di setiap build sejak 2026-11-27, terakhir `ee09732` (smoke situs 200) `[DOK: demo]` | AC bertahap: AC4 teks kebijakan final menunggu L-08, L-20, PT-24 (gerbang bisnis). Review ulang kode E2E F1-T110 tidak tercatat `[DOK: STATUS.md]`; kode story sendiri sudah direview |
| US-1802 Konten situs di CMS | Berjalan | `a2cd966`, `4507153`; E2E-2 (AC6–AC8) dan E2E-1 (AC1) di `06f0d30`; demo ya | AC7: pratinjau backoffice masih teks polos `<pre>`, belum renderer yang sama dengan situs (`web/backoffice/src/lib/cms/pratinjau.ts` baris 4, TD-25). AC4: pencatatan percobaan 403 belum diuji. AC3: test "promo hanya informasi" belum ada `[DOK: fase-1-qa-cr021.md]` §3.3 |
| US-1101 Pengelolaan konten (CMS) | Berjalan | `a2cd966`; layar CMS backoffice (`web/backoffice/src/app/(terautentikasi)/konten/`); E2E-1 (AC1–AC2) `06f0d30`; demo ya | AC4 (promo tidak mengubah harga) tanpa test (TC-US-1101-5) `[DOK: fase-1-qa-cr021.md]` §3.1 |

**S: 1/3.**

### 4.2 K Web Korporat

| Fase | Butir | Status | Bukti | Sisa |
| --- | --- | --- | --- | --- |
| K1 Akun dan perusahaan | US-1901 Pendaftaran perusahaan mandiri | Berjalan | `40f58bd` (F1-T101), `5f81a18` (F1-T102), `93a8dce` (F1-T102b, CR-035), `426288e` (F1-T103), `616c209` (CR-036); E2E-3 (AC1–AC2, AC6) `06f0d30`; demo ya | Email "sudah punya akun" (Q5=A, lewat US-1001) belum terbukti untuk jalur perusahaan `[TIDAK DIKETAHUI]` |
| | US-1904 Akun HR: masuk, faktor kedua, pemulihan, kelola HR | Berjalan | `5fe53f2`, `8bc5f33`, `18553b1`, `f9fe31b`, `4be14d5` (F1-T85–T108); ADR-032 A32-T1–T6 (`1333225`, `bfbef14`, `8e7b3d5`, `e080d88`, `89f5288`); pemulihan A32-T13 (`81814d2`, `2d7f41c`, `a9711ff`), A32-T15 tuntas dengan E2E (`87e105d`, `korporat-pemulihan.spec.ts` PA-1..PA-11), A32-T14 sampai P5/B8 (`a587fad`); E2E-5..E2E-7 `06f0d30`; demo ya (login kode WhatsApp, 7b812b9) | A32-T14 bagian sesudah B8 dan A32-T16 (uji pemulihan ujung ke ujung) belum tercatat di merge; A32-T10 (adaptor BSP) bergantung pemilihan BSP; AC2 berubah oleh CR-054 `[KEPUTUSAN-1473]` |
| | CR-054 Profil Perusahaan + Super Admin HR | Belum | `[KEPUTUSAN-1473]` | Rincian ditanyakan saat CR-054 disusun |
| K2 Pesan sampai tagihan (urutan CR-051) | US-1905 Katalog paket korporat | Berjalan, **siap ditutup** | `45b3ffa` (C8 + katalog; perbaikan review DBA F-01 dan keamanan F3: `[KEPUTUSAN-570]`, `[KEPUTUSAN-571]`); E2E PS-1 `korporat-pesan.spec.ts` (ada di `80cfefb`); demo `80cfefb` (seed katalog) dan `ee09732` (kartu katalog) | Backlog masih "Menunggu review T1 (code-reviewer, keamanan, DBA)"; vonis review tidak tercatat. AC bertahap PT-62 (gerbang bisnis) |
| | US-1909 Invoice B2B | Berjalan | Paket 4–5a (di `80cfefb`), Paket 5b `01c5a0a`; E2E TG-1..TG-7 `korporat-tagihan.spec.ts`, PS-4b; demo `baa6c60` | AC7 bagian rekening: dari env, belum tercatat E-14 dan belum disetujui orang kedua (TD-440) — sisa teknis, bukan gerbang bisnis. Catatan demo "story US-1909 selesai" bertentangan dengan backlog (§10) |
| | US-1918 Kelola peserta perusahaan | Berjalan (aktif) | P1 backend `f21e18d` di cabang `worktree-agent-aafedd8b…`, belum di `tahap-08-fase-1` (`ee09732`) | P2 web, E2E, demo |
| | US-1919 Kelola grup peserta | Belum | CR-051 P3 | |
| | US-1906 Pesan layanan korporat | Berjalan | Paket 1 `62beac2`, Paket 2 `cfde484`, Paket 3 `ec69a0c`; E2E PS-1..PS-5; demo `80cfefb`; tombol `baa6c60` | Dibuka ulang CR-051 (AC1a–AC1e, snapshot peserta) di P4; AC2 transisi lengkap PT-63, AC5 PT-74, AC6 PT-63 (gerbang bisnis) |
| | US-1907 Unggah daftar peserta | Berjalan | Slice 1 `ad60e0b` (pustaka CSV) | Endpoint, layar, XLSX, CR-051 P5 |
| | US-1920 Batalkan pesanan sebelum dibayar | Belum | CR-051 P6 | |
| | Beranda dasbor perusahaan Aktif | Belum | `[KEPUTUSAN-1439]` | Endpoint ringkasan (TD-351) |
| K3 Pelaksanaan dan hasil | US-1908 bagian HR (kirim undangan, status) | Belum | | Snapshot peserta (US-1906 P4) |
| | US-1911 Penjadwalan setelah lunas | Belum | | Bergantung US-1910 (B3) |
| | US-1912 Rekap kehadiran | Belum | | Sumber kehadiran PT-64 |
| | US-1914 Ringkasan hasil untuk HR | Belum | | US-1913 (P3), US-901 dan US-1917 (I); PT-65 |

**K: 0/15** (1 siap ditutup; hitungan audit 2026-12-07, audit ulang 2026-12-09: 2/15, lihat §3).

### 4.3 B Backoffice

| Fase | Butir | Status | Bukti | Sisa |
| --- | --- | --- | --- | --- |
| B1 Akun admin dan verifikasi | US-201 Verifikasi identitas pasien | Berjalan | Layar antrean verifikasi identitas (`web/backoffice/src/komponen/verifikasi/PanelVerifikasi.tsx`, wireframe C02); backend F1-T62/F1-T64 tidak bernama di pesan merge (`[ASUMSI-03]`); reference implementation `28ed214` | E2E (F1-T70 versi API + backoffice, `[KEPUTUSAN-1494]`); AC2/AC7 pemberitahuan bertahap ke US-1001 (P2) |
| | US-208 Akun dan sub-peran admin | Berjalan | `61e1086` (F1-T67 kelola admin), `452a997` (menu per peran) | Buat/nonaktifkan akun lewat layar (TD-102); AC8 pemberitahuan; E2E |
| | US-103 bagian admin | Berjalan | `4083694` (F1-T76, AC6 realm `admin`) | F1-T79 menu backoffice; faktor kedua tetap TOTP (CR-052 dibatalkan, `[KEPUTUSAN-1559]`) |
| | ~~CR-052 Kode WhatsApp untuk realm `admin`~~ | Dibatalkan | `[KEPUTUSAN-1472]` → `[KEPUTUSAN-1559]` | Dibatalkan 2026-12-08; realm `admin` tetap TOTP (ADR-011) |
| | US-1902 Verifikasi perusahaan | Berjalan | `04f6628` (F1-T104), `a0846e8` (F1-T106), CR-040 `d2e0e87`; E2E-4 (AC1–AC3) `06f0d30`; demo ya | Email AC3 (lewat US-1001); revisi PRD AC5 ke rumusan 401 seragam (TD-37 sisa) |
| | US-1903 Perusahaan dibuatkan Verifikator | Berjalan | Backend F1-T105 (`[ASUMSI-03]`), layar F1-T106 `a0846e8` | Lampiran dokumen perusahaan; E2E |
| | US-1916 Pengelolaan perusahaan | Berjalan | Antrean verifikasi `a0846e8` | Daftar perusahaan dan anggota HR (TD-39), tampilan pesanan/invoice; E2E |
| B2 Layanan pelanggan dan audit | US-1104 Kelola keluhan | Berjalan | `0ca9239` (review T1 LULUS) | E2E dan demo berlogin belum ada; AC2 bertahap ke Portal Rekanan (R1) |
| | US-1502 Halaman Audit Log | Berjalan | `ffd6f7d` (review T1 keamanan + DBA + kode LULUS) | E2E belum ada; demo menjawab 503 karena `API_AUDIT_READER_DATABASE_URL` tidak diisi `[DOK: demo]` |
| | US-1503 Export audit log | Berjalan | `e1d47a9` (review LULUS) | E2E belum ada |
| B3 Keuangan dan katalog korporat | US-1910 Mutasi bank dan pelunasan | Belum | | Sesudah CR-051 (D-2); jurnal korporat (FD-B) |
| | US-809 Pengaturan margin per rekanan | Berjalan | Margin per rekanan di master C8 `45b3ffa`; margin default 5% (`[KEPUTUSAN-1310]`, `[KEPUTUSAN-1311]`, ada di `80cfefb`) | Halaman pengaturan untuk Keuangan (TD-430); E2E |
| | US-812 Parameter bisnis | Belum | | |
| | Gambar paket per jenis layanan | Belum | `[KEPUTUSAN-1471]` | Object storage di demo (TD-502) |
| B4 Rekanan dan tenaga kesehatan | US-205 Onboarding rekanan | Berjalan | C8 master rekanan dan harga `45b3ffa` | Alur onboarding penuh |
| | US-203, US-204, US-206, US-207 (+AC5), US-110 bagian backoffice, US-1003 bagian admin | Belum (6 butir) | | US-203 bergantung backend US-202 (FD-D1); US-206 bergantung EN-20 (FD-D2) |
| B5 Keuangan lanjutan dan kepatuhan | US-807, US-808, US-810, US-811, US-1405, US-1603, US-1701 | Belum (7 butir) | | US-808 PT-36; US-1405 EN-21; US-1603 sebagian PT-24; US-1701 paling akhir |

**B: 0/28** (hitungan audit 2026-12-07; audit ulang 2026-12-09: 1/28, lihat §3).

### 4.4 P Aplikasi Pasien

Layar dikerjakan di repositori mobile (CR-019). Butir "Berjalan" di bawah baru sebatas backend di repositori ini.

| Fase | Butir | Status | Bukti | Sisa |
| --- | --- | --- | --- | --- |
| P1 Pasien terverifikasi | US-101 Registrasi | Berjalan | `998157d` (F1-T50/T51); nomor WhatsApp wajib B48-T5 (di `951f8b8`); E2E tingkat API/Keycloak `pasien-wa.spec.ts`; demo `951f8b8` (alur penuh lulus) | Layar mobile |
| | US-103 bagian pasien | Berjalan | `acd7d3e` (F1-T55, F1-T72–T74), `4083694` (F1-T76), CR-048 P1 `0fe12b6`; E2E `pasien-wa.spec.ts` | Layar mobile; lama sesi pasien `[TIDAK DIKETAHUI]` (CR-048) |
| | US-104 Persetujuan | Berjalan | Backend F1-T49 (`[ASUMSI-03]`) | Teks AC1 menunggu L-08/PT-24; layar |
| | US-105 Profil | Berjalan | `45c4b1f` (F1-T56, AC1–AC3) | F1-T57 ubah email; layar |
| | US-106 Unggah NIK dan KTP | Berjalan | `28ed214` (reference implementation, review T1 LULUS) | Layar |
| P2 Konsultasi dan pembayaran | US-801 Ringkasan harga | Berjalan | Fungsi PPN (Paket 1 `62beac2`) | Ringkasan pasien |
| | US-802 Pembayaran | Berjalan | Slice 1 `820b9b1` | PT-36; slice berikutnya |
| | US-1001 Notifikasi pasien | Berjalan | Slice 1 `4234929`, slice 2 `60bcd30` | Slice 3–5; notifikasi pasien mati di demo (`NOTICE_APP_LINK` kosong) |
| | US-1103 Ajukan keluhan | Berjalan | Backend `0ca9239` | Layar |
| | US-107, US-303, US-304, US-305 (pasien), US-306 (pasien), US-310, US-804, US-805, US-806, US-1002, US-110 (pasien) | Belum (11 butir) | | FD-B, FD-E, N2 |
| P3 Klinik/lab, peserta korporat, keluarga | US-401, US-402, US-403, US-404, US-406, US-601, US-602, US-902, US-1102, US-108, US-109, US-1908 (peserta), US-1913, US-1915 | Belum (14 butir) | | I1 (PT-05); backend US-1913/US-1915 dapat dibangun di jalur K3 |
| P4 Hak subjek data | US-1601, US-1602, US-1604, US-1605 | Belum (4 butir) | | US-1605 terblokir PT-24, L-06 |

**P: 0/38** (9 berjalan sebatas backend).

### 4.5 N Aplikasi Nakes

| Fase | Butir | Status |
| --- | --- | --- |
| N1 Akun dan pendaftaran | US-202; US-103 bagian nakes (realm `nakes`, kode WhatsApp CR-048); US-110 bagian nakes | Belum (3) |
| N2 Layanan konsultasi | US-302; US-305 dan US-306 bagian nakes; US-307; US-308; US-309; US-311; US-1003 bagian nakes | Belum (8) |

**N: 0/11.** Layar mulai Januari 2027 `[USER]` (Q53-5a), go-live 2027-03-01 bersama aplikasi pasien `[KEPUTUSAN-1478]`. Prasyarat: FD-D1 **sebelum 2027-01-01** (realm `nakes`, kontrak `nakes.json` untuk US-202, kontrak konsultasi; butir D-09 `[DOK: rencana-mobile-20-hari.md]`), FD-M, FD-E. Backend N1–N2 dikerjakan di jalur 2 (§6.3a).

**Risiko jadwal Nakes:** ±2 bulan (2027-01-01 – 2027-03-01) untuk 11 butir layar termasuk chat dan video, dan ±6 minggu bila aplikasi juga harus lolos pengajuan toko sebelum 2027-02-12 `[DOK: 07-phase-plan.md]` §5. Ini paling ketat di seluruh rencana (§6.5).

### 4.6 R Portal Rekanan

| Fase | Butir | Status |
| --- | --- | --- |
| R1 Portal rekanan | US-301; US-1201; US-1202; US-1203; US-110 bagian portal | Belum (5) |

**R: 0/5.** Prasyarat FD-D2 (EN-20) dan US-206 (B4). US-1104 AC2 ditutup di sini.

### 4.7 M Web RME (menyusul, bersyarat `[KEPUTUSAN-1475]`)

| Fase | Butir | Status |
| --- | --- | --- |
| M1 Fondasi RME dan akun | EN-22 (enabler); US-1301; US-1302; US-1303; US-110 bagian RME | Belum (4 butir story) |
| M2 Layanan fasyankes | US-1304; US-1306; US-1307; US-1310 | Belum (4) |
| M3 SATUSEHAT | US-1309 | Belum (uji bergantung PT-32) |

**M: 0/9.**

### 4.8 I Partner Integration API

| Fase | Butir | Status |
| --- | --- | --- |
| I1 Kontrak dan aliran inti | US-1401; US-901; US-1402; US-1403; US-1404 | Belum (5) |
| I2 Korporat | US-1917 | Belum (PT-74) |

**I: 0/6.** US-1401 dan US-901 masuk urutan minimum K3 `[KEPUTUSAN-534]`.

### 4.9 F Fondasi (story tanpa layar)

| Butir | Status | Bukti | Sisa |
| --- | --- | --- | --- |
| US-1504 Perlindungan audit log | **Selesai** | `4e93cf9` (F1-T68: arch-check OpenAPI tanpa ubah/hapus audit = AC1, `audit_guard` 401/404 + security log = AC2, matriks hak DB semua role/partisi; review LULUS `[KEPUTUSAN-296]`); `a9640ff` (F1-T24/T25 audit-verify: rantai SHA-256, jangkar, peringatan = AC3). Butir tanpa layar: syarat 3 dipenuhi test integrasi (`[KEPUTUSAN-1492]`); E2E web juga memeriksa `audit-verify: rantai utuh` | AC bertahap: peringatan email AC3 menunggu EN-16 (FD-E, fase lain) |
| US-1501 Pencatatan event audit | Berjalan | F1-T69 (`[ASUMSI-03]`); event korporat `6488c41` (F1-T109, review T1 keamanan + DBA LULUS) | Event fase berikutnya ditambahkan per story; AC3 email |
| US-803 Pembagian dana per transaksi | Berjalan | Irisan 1 `f1904ed`, irisan 1–2 `f0dff1f` | Irisan 3–5 diparkir sampai `payment_capture`, `order_price_lock`, `partner_bank_account` |
| US-1406 Integrasi pihak ketiga | Berjalan | DOKU slice 1 `820b9b1`; email `60bcd30` | Video; kurir di luar rilis |
| US-1606 Retensi dan pemusnahan otomatis | Belum | | Terblokir PT-24 |

**F: 1/5.**

### 4.10 Fase Fondasi (enabler; tidak dihitung sebagai butir)

| Fase | Isi | Status | Dibutuhkan oleh |
| --- | --- | --- | --- |
| FD-A Fondasi inti | EN-01–EN-11, EN-13, EN-14, UI-01, UI-03; komponen kode WhatsApp bersama (ADR-032, CR-048) | Sebagian besar ter-merge (F1-T01–F1-T43, F1-T59–F1-T69 menurut pesan merge atau `[ASUMSI-03]`) | Semua |
| FD-M Fondasi mobile | EN-12, UI-02, kerangka aplikasi nakes | Belum (repositori mobile) | P, N |
| FD-B Uang dan notifikasi | EN-24 (`9b4dec1`), adaptor pembayaran, jurnal, mesin refund, kanal email, UI-04 | Berjalan | K2, B3, B5, P2 |
| FD-C Integrasi dan staging | EN-21, EN-15 | Belum (PT-39 untuk staging) | K3, I, R |
| FD-D1 Backend siap untuk layar Nakes (**target 2026-12-31**, `[KEPUTUSAN-1478]`, `[KEPUTUSAN-1497]`) | D-09: realm `nakes` (EN-17 bagian backend, kode WhatsApp CR-048 realm `nakes`); kontrak `openapi/nakes.json` dengan backend US-202; kontrak OpenAPI konsultasi US-303–US-311 dan AsyncAPI realtime EN-19 diterbitkan lebih dulu (kontrak dulu, implementasi menyusul di N2/FD-E) | Belum | N1, N2, B4 (US-203) |
| FD-D2 Kerangka portal | EN-20 | Belum | B4, R |
| FD-E Konsultasi real-time dan observability | EN-16, EN-18, EN-19 | Belum | P2, N2 |
| FD-G Privasi | EN-23 | Belum; sebagian PT-24 | P4, B5 |
| FD-F Rilis | EN-25, UI-05, EN-26, EN-27, adaptor BSP (A32-T10) | Belum | Go-live |

### 4.11 Koreksi sel status backlog (diterapkan di `docs/backlog.md`)

| Butir | Sel lama | Sel baru | Alasan |
| --- | --- | --- | --- |
| US-1801 | Backlog | Selesai (audit CR-053) + hash | §4.1 |
| US-1802, US-1101 | Backlog | Berjalan + sisa | Kode, E2E, dan demo ada; sisa §4.1 |
| US-1504 | Backlog | Selesai (audit CR-053) + hash | §4.9 |
| US-1501 | "menunggu review T1 security + DBA" | ditambah: review LULUS `6488c41` | Pesan merge `6488c41` |
| US-1502 | "menunggu review T1" | Berjalan: review LULUS `ffd6f7d`, E2E belum | Pesan merge |
| US-1503 | "Selesai kode dan test" | diawali Berjalan (E2E belum) | Definisi §2.2 |
| US-1104 | "Selesai kecuali AC2" | Berjalan (E2E belum) | Definisi §2.2 |
| US-104, US-105, US-106, US-201, US-208, US-1904 | Backlog | Berjalan + bukti | Kode di-merge (§4.2–§4.4) |

Tidak dikoreksi (sel sudah "Sebagian/Dikerjakan" dan sesuai audit): US-101, US-103, US-1901–US-1903, US-1906, US-1907, US-1909, US-1916, US-1918, US-801–US-803, US-1001, US-1103. US-1905 dan US-809 tidak disunting di cabang kerja ini karena barisnya berbeda antara basis cabang dan ujung `tahap-08-fase-1` (§10); koreksinya: US-1905 "Berjalan, siap ditutup (vonis review belum tercatat)", US-809 "Berjalan (margin per rekanan C8 `45b3ffa`, default 5%)".

---

## 5. Pemetaan dari rencana lama

### 5.1 Fase lama ke fase baru

| Fase lama (phase plan v0.5, CR-047, CR-051) | Isi | Fase baru |
| --- | --- | --- |
| Fase 1 fondasi | EN-01–EN-14, UI-01–UI-03 | FD-A, FD-M |
| Fase 1 MVP pasien terverifikasi | US-101, US-103, US-104, US-105, US-106 | P1 |
| | US-201, US-208 | B1 |
| | US-1501, US-1504 | F (FD-A) |
| | CR-017, CR-018 (sebagian digantikan CR-048) | P1, B1, N1, M1 per realm |
| Fase 1 CR-021 | US-1801, US-1802, US-1101 | S1 |
| | US-1901, US-1904 | K1 |
| | US-1902, US-1903, US-1916 | B1 |
| Fase 1 CR-047 (dimajukan dari Fase 2/3) | K2, K3 korporat | K2, K3, B3; bagian peserta → P3; US-1917 → I2 |
| | BO kelompok B dan C | B1–B5 |
| | Prasyarat kelompok P | FD-B, FD-C, FD-D1, FD-D2, I1 |
| | Kelompok D (F1-T70/T71/T80/T110, ADR-032, ADR-030, TD) | E2E per fase, K1, FD-A |
| CR-051 | US-1918, US-1919, US-1920, perubahan US-1906/US-1907 | K2 |
| Baru 2026-12-07 | CR-052; CR-054; KEPUTUSAN-1439; KEPUTUSAN-1471 | B1; K1; K2; B3 |
| Gerbang re-plan 2026-12-11 (G-05) | Penetapan tanggal go-live | Titik pantau laju 2026-12-11 `[KEPUTUSAN-1477]` + gerbang per fase aplikasi (§7.1) |
| Fase 2 | EN-15 / EN-16, EN-18, EN-19 / EN-17 / EN-20 / EN-24, UI-04 | FD-C / FD-E / FD-D1 + FD-M / FD-D2 / FD-B |
| | US-107, US-303, US-304, US-305/306 (pasien), US-310, US-801–US-806, US-1001, US-1002, US-110 (pasien) | P2 (US-803 → F) |
| | US-202, US-302, US-305/306 (nakes), US-307–US-309, US-311, US-1003 (nakes), US-110 (nakes) | N1, N2 |
| | US-203–US-207, US-110 (BO), US-1003 (admin), US-808, US-809, US-812 | B3, B4, B5 |
| | US-301 | R1 |
| | US-1406 | F |
| Fase 3 | EN-21 / EN-22 / EN-23 / EN-25, UI-05 | FD-C + I1 / M1 / FD-G / FD-F |
| | US-401–US-404, US-406, US-601, US-602, US-902, US-1102, US-108, US-109 | P3 |
| | US-901, US-1401–US-1404 | I1 |
| | US-807, US-810, US-811, US-1405, US-1603, US-1701 | B5 |
| | US-1103 → P2; US-1104, US-1502, US-1503 → B2 | |
| | US-1201–US-1203 | R1 |
| | US-1301–US-1304, US-1306, US-1307, US-1309, US-1310 | M1–M3 |
| | US-1601, US-1602, US-1604, US-1605 → P4; US-1606 → F | |
| Fase 4 (bersyarat) | US-405, US-1305, US-501–US-504, US-1308, US-701–US-706, US-1406 kurir | Di luar rilis 2027-03-01 `[KEPUTUSAN-1476]` |
| Februari 2027 | EN-26, EN-27 | FD-F |

### 5.2 Task F1-T dan paket lain

| Task lama | Untuk | Fase baru | Status `[DOK: git]` |
| --- | --- | --- | --- |
| F1-T01–F1-T43 (kecuali di bawah) | EN-01–EN-11, EN-13, UI-01, UI-03 | FD-A | Di-merge per pesan merge; yang tak bernama `[ASUMSI-03]` |
| F1-T44–F1-T48 | EN-12, UI-02 | FD-M | Belum |
| F1-T49 | US-104 backend | P1 | `[ASUMSI-03]` |
| F1-T50, F1-T51 / F1-T55 / F1-T56 / F1-T59–F1-T61 | US-101 / US-103 / US-105 / US-106 | P1 | `998157d` / `acd7d3e` / `45c4b1f` / `28ed214` |
| F1-T52–F1-T54, F1-T58, F1-T63, F1-T77, F1-T78 | Layar pasien | P1 (repositori mobile) | Belum |
| F1-T57 | US-105 AC4 ubah email | P1 | Belum |
| F1-T62, F1-T64 | US-201 | B1 | `[ASUMSI-03]` |
| F1-T65, F1-T67 | US-208 | B1 | T67 `61e1086`; T65 `[ASUMSI-03]` |
| F1-T66 / F1-T68 / F1-T69 | EN-14 / US-1504 / US-1501 | FD-A / F / F | `[ASUMSI-03]` / `4e93cf9` / `[ASUMSI-03]` |
| F1-T70 | E2E MVP pasien | Dipecah `[KEPUTUSAN-1494]`: versi API + backoffice → B1 (US-201); versi mobile → P1 | Belum |
| F1-T71 | Penutupan Fase 1 | Tidak dipetakan; diganti penutupan per fase aplikasi `[KEPUTUSAN-1495]` | — |
| F1-T72–F1-T74 / F1-T76 | MFA pasien / ubah password | P1, B1 | `acd7d3e` / `4083694`; isi TOTP pasien digantikan CR-048 `[KEPUTUSAN-895]` |
| F1-T75 / F1-T79 | Daftar ulang TOTP / menu backoffice | P1, B1 | Belum; F1-T75 batal bila CR-048/CR-052 berlaku `[KEPUTUSAN-656]` |
| F1-T80 | E2E MFA pasien | P1 | Bagian web/Keycloak ada (`pasien-wa.spec.ts`) |
| F1-T81–F1-T84 | Dokumen gate dan desain CR-021 | Riwayat | Selesai |
| F1-T85–F1-T88, F1-T90, F1-T100, F1-T107, F1-T108 | US-1904 | K1 | Di-merge (§4.2) |
| F1-T89, F1-T96, F1-T97 / F1-T91–F1-T95, F1-T111 | US-1801 / US-1101, US-1802 | S1 | `ee51560`, `4507153` / `a2cd966`; T95 `[ASUMSI-03]` |
| F1-T98, F1-T99 / F1-T101–F1-T103, F1-T102b | Migrasi A20 / US-1901 | K1 | `dcafb4c` / §4.2 |
| F1-T104 / F1-T105 / F1-T106 | US-1902 / US-1903 / US-1902, US-1903, US-1916 | B1 | `04f6628` / `[ASUMSI-03]` / `a0846e8` |
| F1-T109 / F1-T110 | US-1501 / E2E CR-021 | F / S1, K1, B1 | `6488c41` / `b52582c`, `06f0d30` |
| ADR-032 A32-T1–T6, T12–T16 | Komponen kode WhatsApp (FD-A) + US-1904 | K1 | §4.2; T7–T9, T12, T16 tidak terlihat di pesan merge |
| A32-T10, A32-T11 | Adaptor BSP, dokumen | FD-F, K1 | Belum |
| CR-048 B48-Tn | Kode WhatsApp per realm | `pasien` → P1, `admin` → B1 (lewat CR-052), `nakes` → N1, `rme` → M1 | B48-T2/T3 `0fe12b6`, B48-T5 di `951f8b8` |
| CR-047 Paket 1–5b | US-1906, US-1909, FD-B (EN-24) | K2, FD-B | `62beac2`, `cfde484`, `ec69a0c`, `80cfefb`, `01c5a0a` |
| CR-051 P1–P6 | US-1918, US-1919, US-1906, US-1907, US-1920 | K2 | P1 `f21e18d` (cabang); P2–P6 belum |
| Tech debt bertarget "sebelum penutupan Fase 1" | — | Syarat penutupan fase aplikasi pemilik modul `[KEPUTUSAN-1495]` | Per baris TD |
| Tech debt bertarget production/staging | — | FD-C, FD-F | Per baris TD |

---

## 6. Urutan dan target tanggal

### 6.1 Batasan

| Batasan | Nilai | Sumber |
| --- | --- | --- |
| Set prioritas CR-047 | 2026-12-15 | `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §17.1 |
| Titik pantau laju | 2026-12-11 | `[KEPUTUSAN-1477]` |
| Gerbang alur korporat + Backoffice inti | 2027-01-15 | `[KEPUTUSAN-540]`, `[KEPUTUSAN-1477]` |
| Pembekuan fitur | 2027-01-29 | `[DOK: 07-phase-plan.md]` §4 |
| Pengajuan toko aplikasi (aplikasi pasien) | Paling lambat 2027-02-12 | `[DOK: 07-phase-plan.md]` §5 |
| Go-live | 2027-03-01 (web + Portal Rekanan + aplikasi pasien + aplikasi nakes; backend mobile siap) | `[KEPUTUSAN-1474]`, `[KEPUTUSAN-1475]`, `[KEPUTUSAN-1478]` |
| Mulai layar Aplikasi Nakes | Januari 2027 | `[USER]` Q53-5a |
| Backend siap untuk layar Nakes (FD-D1) | Paling lambat 2026-12-31 | Turunan `[KEPUTUSAN-1478]` (arahan orkestrator), `[KEPUTUSAN-1497]` |
| Mulai layar Aplikasi Pasien | **2026-12-07 `[KEPUTUSAN-1488]`** oleh mobile developer terpisah (menggantikan `[ASUMSI-CR053-1]` pertengahan Desember; hitungan §6 yang memakai asumsi itu menjadi lebih longgar ±1 minggu) | — |
| Laju terukur | Rata-rata 2026-11-18 – 11-29 ±26 jam-task/hari; laju sejak 2026-11-30 belum diukur di dokumen `[TIDAK DIKETAHUI]` | `[DOK: cr/CR-047-bo-korporat-fase-1.md]` §8.2 |
| Skenario laju | A 30, B 20, C 12 jam-task terencana per hari kalender | `[ASUMSI-05]` |

### 6.2 Jalur kerja

- **Jalur 1, Korporat + Backoffice + Situs** (U-2, D-1, D-2): satu story tuntas sekali jalan, ditambah Fondasi dan Integrasi yang dibutuhkannya.
- **Jalur 2, backend mobile** (`[KEPUTUSAN-1474]`, `[KEPUTUSAN-1478]`: seluruh backend mobile siap): FD-D1 lebih dulu (sebelum 2027-01-01), lalu backend P1–P4 dan N1–N2 (§6.3a). Porsi kapasitas Claude untuk jalur ini `[TIDAK DIKETAHUI]`; kedua jalur memakai kapasitas sesi yang sama, jadi setiap jam-task jalur 2 menggeser tanggal jalur 1.
- **Jalur mobile** (repositori terpisah): FD-M, layar P mulai 2026-12-07 `[KEPUTUSAN-1488]`, layar N mulai Januari 2027 `[USER]`.

### 6.3 Urutan jalur 1 (estimasi) `[KEPUTUSAN-1493]`

Ukuran kelas mengikuti `[KEPUTUSAN-178]`/`[KEPUTUSAN-531]` dan angka CR-047 §3, rentang ±25%.

| Urutan | Fase | Isi | Sisa (jam-task) | Dasar |
| --- | --- | --- | --- | --- |
| 1 | K2 | CR-051 ±77 + sisa US-1907 ±12 + penutupan US-1905/US-1909 (TD-440) ±9 | 98 | `[DOK: cr/CR-051-peserta-grup-wizard.md]` §9; `[ASUMSI-CR053-2]` |
| 2 | S1 + B2 penutupan | US-1802 AC3/AC4/AC7, US-1101 AC4 ±6; E2E US-1104, US-1502, US-1503 ±6 | 12 | `[ASUMSI-CR053-3]` |
| 3 | B3 + sisa FD-B | US-1910 21 + mutasi bank 6 + jurnal korporat 12 + US-809 12 + US-812 12; sisa US-802/US-803 ±30 | 93 | CR-047 §3.1–§3.3; `[ASUMSI-CR053-4]` |
| 4 | B1 CR-052 + K1 CR-054 + Beranda dasbor | Ukuran `[TIDAK DIKETAHUI]` sampai CR-052/CR-054 dirinci; perkiraan kasar ±24 + ±24 + ±12 | ±60 | `[ASUMSI-CR053-5]` |
| 5 | K1 + B1 penutupan | US-1901 email ±3 + sisa ADR-032 ±25; F1-T70 versi API 3 + US-208 AC8 6 + US-1902 AC3 ±3 + US-1903 lampiran ±3 + US-1916 sisa 6 + F1-T79 4 | 53 | ADR-032; CR-047 §3; `[ASUMSI-CR053-3]` |
| 6 | FD-C + I1 minimum | EN-21 30 + US-1401 21 + US-901 12 + EN-15 24 | 87 | CR-047 §3.4 |
| 7 | K3 + I2 | US-1908 HR 15 + pengerasan undangan 6 + US-1911 6 + US-1912 12 + US-1914 12 + test kanal turunan 6 + backend US-1913 6 dan US-1915 6 + US-1917 12 | 81 | CR-047 §3.1 |
| 8 | B4 + FD-D2 | US-203 12, US-204 12, US-205 21, US-206 12, US-207 21 + AC5 12, US-110 BO 9, US-1003 admin 6; EN-20 10 (EN-17 realm 8 pindah ke FD-D1 jalur 2) | 115 | CR-047 §3.2–§3.4 |
| 9 | B5 | US-807 15, US-808 21, US-810 12, US-811 21, US-1405 12, US-1603 21, US-1701 12; mesin refund US-806 21; backend US-1602 6 | 141 | CR-047 §3.2–§3.4 |
| 10 | R1 | US-301, US-1201–US-1203, US-110 portal | ±54 | Draf v0.1 §6.4 (kelas `[KEPUTUSAN-178]`) |
| | **Total jalur 1** | | **±793** | |

### 6.3a Jalur 2: backend mobile `[KEPUTUSAN-1497]`

| Urutan | Fase | Isi | Sisa (jam-task) | Target | Dasar |
| --- | --- | --- | --- | --- | --- |
| 2-1 | FD-D1 | Realm `nakes` (EN-17 bagian backend) 8; backend + kontrak `nakes.json` US-202 ±12; kontrak OpenAPI konsultasi US-303–US-311 dan AsyncAPI EN-19 (kontrak saja) ±8 | ±28 | **2026-12-31** | CR-047 §3.4 (EN-17 8); D-09 `[DOK: rencana-mobile-20-hari.md]`; `[ASUMSI-CR053-7]` |
| 2-2 | P1 backend sisa | F1-T57 ubah email (D-08), D-01/D-03 lingkungan dan akun uji mobile | `[TIDAK DIKETAHUI]` | Sebelum layar P1 butuh (rencana mobile) | `[DOK: rencana-mobile-20-hari.md]` tabel D-01–D-09 |
| 2-3 | FD-E + backend N2/P2 | EN-16, EN-18, EN-19; backend konsultasi, pembayaran pasien, refund, notifikasi | Termasuk sisa Fase 2 ±167 CR-047 §10.1 | Sebelum pembekuan 2027-01-29 | CR-047 §10.1 |
| 2-4 | Backend P3/P4 | Klinik/lab (bersama I1), hak subjek data | Termasuk sisa Fase 3 CR-047 §10.1 | Sebelum pembekuan | CR-047 §10.1 |

FD-D1 dikerjakan **di antara** butir jalur 1 sebelum 2026-12-31. Pada laju 20, ±28 jam-task menggeser tanggal jalur 1 §6.4 sekitar 1–2 hari; pada laju 12 sekitar 2–3 hari.

### 6.4 Target per fase (dari 2026-12-08)

Tanggal = 2026-12-08 + ⌈kumulatif ÷ laju⌉ − 1 hari kalender. Kolom laju 20 adalah target; kolom laju 12 menunjukkan risiko.

| Urutan | Fase | Kumulatif | Laju 20 | Laju 12 | Terhadap batasan |
| --- | --- | --- | --- | --- | --- |
| 1 | K2 | 98 | 2026-12-12 | 2026-12-16 | Set prioritas 2026-12-15 tercapai di laju 20 |
| 2 | S1 + B2 penutupan | 110 | 2026-12-13 | 2026-12-17 | |
| 3 | B3 + FD-B | 203 | 2026-12-18 | 2026-12-24 | US-1910 (set prioritas) lewat 2026-12-15 di kedua laju |
| 4 | CR-052, CR-054, Beranda | 263 | 2026-12-21 | 2026-12-29 | Ukuran belum dirinci |
| 5 | K1 + B1 penutupan | 316 | 2026-12-23 | 2027-01-03 | |
| 6 | FD-C + I1 minimum | 403 | 2026-12-28 | 2027-01-10 | Staging butuh PT-39 |
| 7 | K3 + I2 | 484 | 2027-01-01 | 2027-01-17 | **Laju 12 lewat gerbang 2027-01-15** |
| 8 | B4 + FD-D2 | 599 | 2027-01-06 | 2027-01-26 | Bila laju < 20: pindah ke jadwal aplikasi pasien `[KEPUTUSAN-1477]` |
| 9 | B5 | 740 | 2027-01-13 | 2027-02-07 | Laju 12 lewat pembekuan |
| 10 | R1 | 793 | 2027-01-16 | 2027-02-12 | Laju 12 lewat pembekuan |

Tanggal di atas belum memuat FD-D1 (jalur 2, §6.3a), yang menggeser 1–3 hari.

Di laju 12, urutan 7 (K3) sudah lewat gerbang 2027-01-15. Pilihan yang tersedia tanpa keputusan baru: memajukan K3 di depan urutan 4 (CR-052/CR-054/Beranda), sehingga alur korporat ujung ke ujung selesai ±2027-01-12 di laju 12 `[KEPUTUSAN-1493]`. Urutan final ditetapkan orkestrator di titik pantau 2026-12-11 dari laju terukur.

### 6.5 Pemeriksaan go-live 2027-03-01 (setelah `[KEPUTUSAN-1474]`–`[KEPUTUSAN-1476]`, `[KEPUTUSAN-1478]`)

- **Backend/web dalam rilis:** jalur 1 ±793 + EN-17 realm 8 (pindah ke jalur 2) + sisa Fase 2/3 di luar jalur 1. CR-047 §10.1 memberi sisa Fase 2/3 backend/web ±585, yang memuat RME dan backend Nakes. Dengan RME ±223 dikeluarkan (`[KEPUTUSAN-1475]`; anggapan bahwa RME seluruhnya termasuk ±585 adalah `[ASUMSI-CR053-6]`), sisa ±362 (termasuk backend US-202 dan kontrak FD-D1). Total **±1.163 jam-task**; karena R1 ±54 kini di jalur 1 dan mungkin juga termasuk ±585, batas bawah ±1.109.
  - Sampai pembekuan 2027-01-29 (53 hari kalender dari 2026-12-08), laju yang dibutuhkan ±21–22 jam-task per hari.
  - Laju 20: selesai ±2027-02-01 sampai 02-04, go-live (rumus pembekuan + 31 hari) ±2027-03-04 sampai 03-07. Laju 12: selesai ±2027-03-10 sampai 03-14, go-live ±2027-04-10 sampai 04-14.
- **Jalur mobile:** ≥ ±383 jam-task `[DOK: 07-phase-plan.md]` §6.8.2 untuk layar pasien + nakes (pembagian per aplikasi `[TIDAK DIKETAHUI]`). Kapasitas tercatat: satu mobile developer ±40 jam/minggu `[DOK: 07-phase-plan.md]` §2 ≈ ±5,7 jam per hari kalender. Bila layar pasien mulai 2026-12-15 `[ASUMSI-CR053-1]` dan layar nakes 2027-01-01, sampai pengajuan toko 2027-02-12 tersedia ±59 hari untuk pasien dan ±42 hari untuk nakes. Dengan satu developer untuk kedua aplikasi, ±383 jam-task butuh ±6,5 jam per hari kalender sejak 2026-12-15, di atas kapasitas tercatat; siapa yang membangun dan berapa orang `[TIDAK DIKETAHUI]` (Q53-6).
- **Risiko jadwal Aplikasi Nakes (`[KEPUTUSAN-1478]`):** ±2 bulan (2027-01-01 – 2027-03-01), atau ±6 minggu sampai pengajuan toko, untuk 11 butir termasuk chat dan video real-time (EN-18 LiveKit, EN-19 WebSocket), MFA kode WhatsApp, dan kunci aplikasi 15 menit (CR-009). Mitigasi yang tersedia di repositori ini: FD-D1 siap 2026-12-31 (realm, `nakes.json`, kontrak konsultasi lebih dulu) dan FD-E sebelum pertengahan Januari, supaya layar nakes tidak menunggu backend. Mitigasi kapasitas mobile adalah keputusan user (Q53-6).
- **Ketergantungan Pasien ↔ Nakes (tinjauan Tech Lead):** konsultasi pasien (US-304–US-306, P2) butuh tenaga kesehatan yang membuka jadwal (US-302), menerima sesi (US-305/US-306 bagian nakes), dan menulis catatan/resep (US-308, US-309) di Aplikasi Nakes. Bila Aplikasi Nakes terlambat, layanan konsultasi di aplikasi pasien tidak dapat dibuka pada 1 Maret walaupun aplikasi pasien siap.
- **Klinik/lab (P3)** bergantung pada I1 dan rekanan pertama (PT-05).
- Syarat yang tidak bisa dikurangi tetap berlaku: izin, audit keamanan, UAT `[DOK: 00-project-brief.md]` P8.2 butir 5–7; data korporat nyata G-25/G-26 `[DOK: 07-phase-plan.md]` §9.

---

## 7. Dampak

### 7.1 Gate Tahap 8 per fase aplikasi `[KEPUTUSAN-1495]`

- Penutupan dan gate dijalankan **per fase aplikasi** (mis. K2, B3), bukan per Fase 1/2/3 global. Laporan: `docs/fase-<kode>-laporan.md`. Isi gate: semua butir fase Selesai (§2.2, AC bertahap tercantum), verify/CI hijau, functional test QA fase itu tanpa bug Critical/High, consistency review, persetujuan user. Fact-check penuh tetap di gate.
- Tahap 8 `selesai` setelah semua fase aplikasi dalam rilis 2027-03-01 lulus gate. Tahap 9–13 dijalankan per rilis (rilis 1 Maret; rilis berikutnya untuk RME, antrean, home visit, produk).
- Gerbang 2027-01-15 menjadi gerbang gabungan S1, K1–K3, B1–B3 (B4/B5 ikut bila laju ≥ ±20, `[KEPUTUSAN-1477]`).
- Perubahan berkas runbook `.claude/skills/runbook/SKILL.md` dan `references/tahap-08-development.md` sudah dilakukan setelah user menyetujui Q53-8 `[KEPUTUSAN-1489]`.

### 7.2 Templat laporan per jam `[KEPUTUSAN-1496]`

Setiap ID disertai uraian singkat. Angka x/y = butir Selesai / total butir jalur (definisi §2.2).

```
Laporan HH:MM UTC — Ruang Sehat
Progres per aplikasi (Selesai/total butir)
- Situs + CMS: x/3 · sedang: <ID judul — bagian yang dikerjakan> · berikutnya: <ID judul>
- Web Korporat: x/15 · sedang: <ID judul — bagian> · berikutnya: <ID judul>
- Backoffice: x/28 · sedang: <ID judul — bagian / "tidak ada"> · berikutnya: <ID judul>
- Aplikasi Pasien (backend di repo ini; layar repo mobile): x/38 · sedang: <ID judul — bagian backend>
- Aplikasi Nakes: x/11 · backend FD-D1 (target 31 Des): <bagian> · layar: <mulai Januari 2027 / ID sedang>
- Portal Rekanan x/5 · Integrasi x/6 · Fondasi x/5 · Web RME (menyusul) x/9
Total rilis 1 Maret: x/111 · total semua: x/120
Masuk cabang sejak laporan lalu
- <hash> <ID judul> — <arti bagi pengguna, satu kalimat>
Demo: build <hash> (<tanggal>) membawa <ID judul>; belum dibangun ulang: <ID>
Menunggu user
- <Qxx> <pertanyaan singkat dengan uraian dan batas waktu>
```

Contoh isi per audit 2026-12-09: Situs 1/3 · Web Korporat 2/15 · Backoffice 1/28 · Aplikasi Pasien 0/38 · Nakes 0/11 · Portal 0/5 · Integrasi 0/6 · Fondasi 1/5 · RME 0/9; rilis 1 Maret 5/111; semua 5/120. (Contoh audit 2026-12-07: Web Korporat 0/15, Backoffice 0/28; rilis 2/111; semua 2/120.)

### 7.3 Penghitung "Fase 1 90/104"

- Angka 90/104 hitungan orkestrator (satuan task, bukan story) dan **tidak terverifikasi** dari dokumen `[DOK: STATUS.md]`. Dicatat sekali di `docs/STATUS.md` sebagai riwayat, lalu diganti x/y per aplikasi `[KEPUTUSAN-1496]`.
- Penghitung set prioritas CR-047 (target 2026-12-15) tetap dilaporkan satu baris sampai 2026-12-15; butirnya sudah tercakup di K2, B1, B2, B3.

### 7.4 Dokumen

| Dokumen | Perubahan | Status |
| --- | --- | --- |
| `docs/cr/CR-053-fase-per-aplikasi.md` | Berkas ini | Diterapkan |
| `docs/07-phase-plan.md` | v0.6: bagian "v0.6 CR-053: fase per aplikasi" + riwayat; isi lama tetap sebagai riwayat | Diterapkan |
| `docs/STATUS.md` | Catatan Tahap 8: status per aplikasi x/y, butir aktif, 90/104 sebagai riwayat | Diterapkan |
| `docs/backlog.md` | Sel status yang tertinggal (§4.11) | Diterapkan (kecuali US-1905, US-809, §10) |
| `docs/backlog.md` bagian Change Request | Entri ringkas CR-053 sesudah CR-051 | **Oleh orkestrator saat merge** (titik sisip berbeda antara basis cabang kerja dan ujung `tahap-08-fase-1`, §10) |
| `docs/decision-log.md` | Register KEPUTUSAN-1490–1497 dan ASUMSI-CR053-1..7 (§9); baris KEPUTUSAN-1478 (target Nakes) | **Oleh orkestrator saat merge** (`[KEPUTUSAN-1211]` butir 5) |
| `docs/traceability.md` | Kolom fase story → kode fase aplikasi | Belum (bagian berikutnya; tidak mengubah BR → story) |
| `docs/cr/CR-047-bo-korporat-fase-1.md`, `docs/fase-1-catatan.md`, `docs/rencana-mobile-20-hari.md` | Catatan rujukan ke CR-053 | Belum |
| `.claude/skills/runbook/references/tahap-08-development.md`, `SKILL.md` | Gate per fase aplikasi | Selesai `[KEPUTUSAN-1489]` |

### 7.5 Dampak scope, waktu, arsitektur

- **Scope:** tidak ada story ditambah atau dihapus oleh CR-053 sendiri. Keputusan user `[KEPUTUSAN-1476]` mengeluarkan 13 story Fase 4 dari rilis 1 Maret (mengubah P8.2 butir 3 "ketujuh layanan" untuk rilis pertama); `[KEPUTUSAN-1475]` menunda Web RME secara bersyarat; `[KEPUTUSAN-1478]` memasukkan Aplikasi Nakes ke rilis 1 Maret.
- **Waktu:** tidak menambah jam-task pengembangan. Tambahan kecil: penutupan per fase `[TIDAK DIKETAHUI]` besarnya.
- **Arsitektur:** tidak ada ADR berubah.
- **Mengubah keputusan lama:** struktur Fase 1/2/3/4 dan gerbang re-plan phase plan v0.5 (UP-65, UP-66); kriteria F1-T70/F1-T71.

---

## 8. Butir terbuka

| No | Pertanyaan `[TIDAK DIKETAHUI]` | Pemilik | Dibutuhkan paling lambat | Catatan |
| --- | --- | --- | --- | --- |
| Q53-6 | Kapan layar Aplikasi Pasien mulai dikerjakan, siapa yang membangun layar Pasien dan Nakes, dan apakah ada tambahan mobile developer? Satu developer ±40 jam/minggu di bawah kebutuhan ±6,5 jam per hari kalender untuk kedua aplikasi (§6.5) | User | Segera (menentukan semua target P dan N) | **Terjawab** sebagian: mobile developer terpisah, mulai 2026-12-07 `[KEPUTUSAN-1488]`; jumlah developer dan pembuat layar Nakes `[TIDAK DIKETAHUI]` |
| Q53-8 | Persetujuan perubahan runbook: penutupan dan gate per fase aplikasi (§7.1) | User | Sebelum gate fase aplikasi pertama | **Terjawab** Setuju `[KEPUTUSAN-1489]` |
| R-1 | Vonis review T1 US-1905 (backlog "menunggu review") | Orkestrator | Penutupan K2 | Bila LULUS, US-1905 Selesai tanpa kode baru |
| R-2 | US-1909: TD-440 dikerjakan sebelum US-1909 ditutup, atau dijadikan AC bertahap? Menurut §2.2 ini sisa teknis, jadi butir tetap Berjalan | Orkestrator; bila diubah menjadi gerbang bisnis, user | Penutupan K2 | |
| R-3 | Ukuran CR-052, CR-054, Beranda dasbor | Orkestrator saat merinci | Sebelum urutan 4 | |

Butir terbuka lama yang tetap berlaku: PT-05, PT-24, PT-32, PT-36, PT-39, PT-53, PT-62–PT-65, PT-74, G-25/G-26, L-08, L-20.

---

## 9. Register (didaftarkan orkestrator saat merge)

| ID | Isi | Alasan |
| --- | --- | --- |
| KEPUTUSAN-1490 | Sembilan jalur S, K, B, P, N, R, M, I, F dengan fase berkode; butir dihitung di jalur aktor utamanya (PRD "Sebagai …"); aktor sistem → F atau I | Permintaan user U-1; pembagian aplikasi `[DOK: 04-arsitektur.md]` §3 |
| KEPUTUSAN-1491 | Story lintas aplikasi dipecah per bagian (US-103, US-110, US-305, US-306, US-1003, US-1908; +10 butir); keputusan user tanpa nomor story (CR-052, CR-054, KEPUTUSAN-1439, KEPUTUSAN-1471) dihitung sebagai butir; total 120 butir | Progres per aplikasi terlihat; tidak ada pekerjaan yang tak terhitung |
| KEPUTUSAN-1492 | Definisi Selesai lima syarat (backend + review, layar, E2E, demo, backlog bercommit); butir tanpa layar: E2E = test integrasi komponen nyata, layar dan demo tidak berlaku; AC bertahap hanya untuk gerbang bisnis atau fase aplikasi lain; "siap ditutup" sebagai keterangan Berjalan | Arahan user "satu story tuntas"; `[KEPUTUSAN-179]` |
| KEPUTUSAN-1493 | Urutan jalur 1 (§6.3) dengan target laju 20 dan risiko laju 12; bila laju terukur 2026-12-11 < 20, K3 dimajukan sebelum CR-052/CR-054/Beranda | `[KEPUTUSAN-1477]` mengutamakan alur korporat ujung ke ujung |
| KEPUTUSAN-1494 | F1-T70 dipecah: versi API + backoffice di B1 (US-201), versi mobile di P1 | Repositori mobile terpisah (CR-019) |
| KEPUTUSAN-1495 | Penutupan dan gate per fase aplikasi menggantikan F1-T71; TD bertarget "penutupan Fase 1" menjadi syarat penutupan fase pemilik modulnya. Perubahan berkas runbook menunggu persetujuan user | Fase global dihapus oleh U-1 |
| KEPUTUSAN-1496 | Laporan per jam memakai x/y per aplikasi (templat §7.2); penghitung 90/104 dihentikan dan dicatat sebagai riwayat tidak terverifikasi | Permintaan user "agar progresnya terlihat" |
| KEPUTUSAN-1497 | Turunan `[KEPUTUSAN-1478]`: fase Fondasi FD-D1 "backend siap untuk layar Nakes" (realm `nakes` EN-17 bagian backend, kontrak `nakes.json` + backend US-202, kontrak OpenAPI konsultasi US-303–US-311 dan AsyncAPI EN-19 diterbitkan lebih dulu; butir D-09) dengan target 2026-12-31 di jalur 2, disisipkan di antara butir jalur 1; EN-17 realm keluar dari urutan B4. Backend N1–N2 seluruhnya bagian "backend mobile" yang wajib siap sebelum pembekuan | Layar Nakes mulai Januari 2027 dan tidak boleh menunggu backend; konsultasi pasien bergantung sisi nakes (§6.5) |
| ASUMSI-CR053-1 | Layar Aplikasi Pasien mulai pertengahan Desember 2026 (dipakai 2026-12-15 untuk hitungan). **Asumsi perencanaan atas instruksi orkestrator; ini fakta bisnis yang belum dijawab user (Q53-6), tidak boleh dipakai sebagai komitmen** | Tanpa tanggal, target P tidak dapat dihitung |
| ASUMSI-CR053-2 | Sisa US-1907 di luar CR-051 ±12; penutupan US-1905/US-1909 termasuk TD-440 ±9 jam-task | Kelas `[KEPUTUSAN-178]` |
| ASUMSI-CR053-3 | Butir kecil penutupan: E2E 2 jam-task per story; test AC kecil ±1–2; US-1902 AC3 ±3; US-1903 lampiran ±3; sisa K1 ±28 | Kelas `[KEPUTUSAN-178]` |
| ASUMSI-CR053-4 | Sisa FD-B (US-802, US-803 irisan 3–5) ±30 jam-task | Kelas `[KEPUTUSAN-178]` |
| ASUMSI-CR053-5 | CR-052 ±24, CR-054 ±24, Beranda dasbor ±12 jam-task (kelas M/M/S) sampai dirinci | Kelas `[KEPUTUSAN-178]`; CR-048 P1 sebagai pembanding realm |
| ASUMSI-CR053-6 | RME ±223 (EN-22 55 + story ±156 + realm `rme` 12) seluruhnya termasuk sisa Fase 3 CR-047 §10.1 | Komposisi ±585 tidak dirinci per story di CR-047 |
| ASUMSI-CR053-7 | FD-D1 di luar EN-17 (8): backend + kontrak `nakes.json` US-202 ±12 (kelas M) dan kontrak konsultasi + AsyncAPI tanpa implementasi ±8 | Kelas `[KEPUTUSAN-178]`; ukuran US-202 penuh tidak dirinci di CR-047 |

---

## 10. Batasan data dan hal yang belum terverifikasi

| Butir | Keterangan |
| --- | --- |
| Basis cabang kerja | Cabang kerja CR ini dibuat dari `d890f17` (= `origin/main`), bukan dari ujung `tahap-08-fase-1` (`ee09732`). Isi CR dan audit memakai dokumen ujung (checkout utama). Suntingan `docs/07-phase-plan.md`, `docs/STATUS.md`, dan baris backlog yang disunting identik antara kedua basis, jadi diharapkan bergabung tanpa konflik; baris backlog US-1905 dan US-809 berbeda sehingga tidak disunting (§4.11) |
| Pertentangan US-1909 | Catatan demo baa6c60 "story US-1909 selesai" `[DOK: demo]` vs backlog "Dikerjakan, BELUM selesai" (AC7, TD-440). CR ini: Berjalan |
| Pertentangan US-1906 | Catatan demo 80cfefb "story US-1906 selesai" vs backlog "Dikerjakan"; CR-051 membuka ulang. CR ini: Berjalan |
| Merge fast-forward | `bde4d17`, `6d8cb7b`, `d1e5929`, `80cfefb`, `5bcdb3d`, `951f8b8`, `2cb92e2`, `ee09732` tidak membawa pesan merge; isinya dibaca dari backlog dan catatan demo |
| Task tak bernama | Status F1-T20, T21, T26–T28, T30, T31, T33, T36, T38, T41, T42, T49, T62, T64–T66, T69, T95, T105 hanya dari `[ASUMSI-03]` |
| ADR-032 | A32-T7–T9, A32-T12, A32-T16 dan bagian A32-T14 sesudah B8 tidak terlihat di pesan merge |
| US-1801 review ulang E2E | Review ulang kode E2E F1-T110 tidak tercatat; kode story sendiri direview LULUS |
| E2E berlogin di demo | Smoke demo tidak menguji alur berlogin (password di `secrets/`) `[DOK: demo]`; syarat 4 dibaca sebagai "build demo memuat butir", bukan "diuji berlogin di demo" |
| Repositori mobile | Status dan tanggal mulai tidak dapat diperiksa dari repositori ini |
| Laju sejak 2026-11-30 | Belum diukur; semua tanggal §6.4–§6.5 bergantung padanya |
| Enabler di backlog | EN-01–EN-14 masih "Backlog" dan EN-24 "Menunggu merge" (sudah `9b4dec1`); tidak dikoreksi karena di luar audit story |
