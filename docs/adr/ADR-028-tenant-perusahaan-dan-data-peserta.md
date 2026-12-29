# ADR-028: Tenant perusahaan, data peserta korporat, impor berkas, dan persetujuan berbagi ringkasan hasil

Status: Diterima (2026-11-19, `[USER]` Telegram "1S3 2Y 3Y 4aV 4bY4cT"; review keamanan dan kepatuhan CR-021 LULUS DENGAN CATATAN; fact-check menyusul)
Merevisi bila diterima: ADR-012 butir 1 dan butir 2, ADR-013 butir 3 (wadah data), ADR-018 (jenis berkas)
Tanggal: 2026-11-19
Catatan 2026-12-09 (CR-057, ADR-036 butir 12): harness isolasi butir 1 mencakup endpoint pembayaran invoice korporat (daftar metode dan biaya, buat percobaan, status percobaan, URL instruksi DOKU), dan tabel `b2b_payment_*` membawa `corporate_client_id` dengan FK komposit ke invoice (tanpa RLS, konsisten dengan butir 1).

## Konteks

- HR mengunggah daftar peserta (Excel/CSV: nama, email/HP, tanggal lahir; NIK hanya bila wajib untuk layanan); peserta menerima undangan email dan memakai akun pasien yang sama `[USER] P2-3`.
- Hasil lengkap hanya untuk peserta; HR melihat rekap kehadiran; ringkasan (misalnya fit/unfit) hanya bila peserta memberi persetujuan `[USER] P2-4`.
- ADR-012 menetapkan RBAC + relasi dengan default deny, isolasi tenant di lapisan aplikasi untuk database Ruang Sehat (tanpa RLS), data sensitif hanya lewat fungsi akses yang menulis E-05, dan 404 untuk objek terlarang `[DOK: adr/ADR-012-otorisasi-dan-isolasi-data.md]`.
- UU PDP menggolongkan data kesehatan sebagai data pribadi spesifik `[SRC-15]` (via BRD BR-105). ADR-013 menetapkan enkripsi tingkat aplikasi per wadah, NIK dalam tiga bentuk, dan crypto-shredding `[DOK: adr/ADR-013-perlindungan-data-pribadi-spesifik.md]`.
- ADR-018 dan NFR-SEC-08 hanya mengizinkan JPG/PNG dan PDF `[DOK: adr/ADR-018-berkas-unggahan.md]` `[DOK: 03-prd.md]`.
- Dasar pemrosesan data karyawan yang diunggah HR dan keabsahan persetujuan berbagi ringkasan dalam relasi kerja `[TIDAK DIKETAHUI]` (L-17, L-18). UU PDP mengenal enam dasar pemrosesan (Pasal 20 ayat (2) `[SRC-440]`), dan pemberi kerja wajib menyelenggarakan pemeriksaan kesehatan tenaga kerja dengan pelaporan hasil kepada otoritas terkait (abstrak PER-02/MEN/1980 `[SRC-441]`), sehingga BR-143 dapat berbenturan dengan kewajiban itu (L-18).
- UU PDP mendefinisikan data kesehatan sebagai keterangan individu yang berkaitan dengan kesehatan atau "pelayanan kesehatan" `[SRC-440]`; status keikutsertaan dan kehadiran peserta karena itu diperlakukan sensitif sampai legal menjawab (L-08, L-18).
- Review keamanan putaran 1 menemukan dua celah Tinggi: kanal turunan yang membocorkan status kesehatan ke HR tanpa persetujuan (KOR-09) dan undangan yang dapat tertaut ke orang yang salah (KOR-12) `[DOK: review/CR-021-security.md]`.

## Keputusan

1. **Relasi otorisasi baru "tenant perusahaan"** (perluasan ADR-012 butir 1) `[KEPUTUSAN-254]`:
   - HR atas data perusahaannya. `corporate_client_id` diambil dari keanggotaan aktif di sesi, bukan dari parameter permintaan.
   - Repository modul Korporat mewajibkan `CorporateScope`. Setiap endpoint `/v1/corporate/*` punya test isolasi otomatis di `scripts/verify.sh` yang mencoba mengakses objek perusahaan lain lewat ID (NFR-SEC-06 diperluas).
   - RLS tidak dipakai di database aplikasi, konsisten dengan ADR-012 butir 5 dan alasan penolakannya.
   - Satu akun HR hanya punya satu keanggotaan aktif (UQ parsial di `corporate_member`); pencabutan atau perpindahan keanggotaan mencabut sesi akun itu (M-51).
   - Harness isolasi mencakup ekspor, unduhan invoice dan berkas, pratinjau impor, endpoint ID anak (keikutsertaan, undangan), job asinkron pembangkit berkas, dan route handler BFF `web/korporat` (H-18).
   - Rekap kehadiran dan data peserta diperlakukan sebagai data sensitif (akses detail oleh selain subjek mencatat E-05, penolakan dicatat gagal) sampai L-08/L-18 menjawab klasifikasinya.
2. **Data peserta terpisah dari data pasien** `[KEPUTUSAN-255]`:
   - Data unggahan HR disimpan di `corporate_participant` (kelas Master, PII dapat dianonimkan), bukan di `care_recipient`.
   - Penautan ke akun pasien hanya terjadi ketika peserta yang sudah masuk di realm `pasien` membuka tautan undangannya dan menerima. Tidak ada pencocokan otomatis berdasarkan email. Token undangan sekali pakai, disimpan sebagai hash, berumur PB-24.
   - Penautan dicatat sebagai baris transaksi (`corporate_invitation_response`) yang merujuk `care_recipient` peserta.
   - HR tidak pernah membaca data akun pasien peserta; HR hanya melihat data yang diunggahnya dan status undangan.
   - **Pengikatan undangan ke orang yang benar** (M-43) `[KEPUTUSAN-267]`:
     - undangan hanya dapat diterima akun pasien yang email terverifikasinya sama dengan email undangan (UP-83). Ini **syarat keamanan**; bila user menolaknya, dicatat sebagai risiko sisa yang diterima user (KOR-12);
     - tautan undangan memakai App Links/Universal Links terverifikasi untuk domain resmi, bukan skema URL kustom; token hanya ditukar setelah peserta masuk di realm `pasien`; mekanisme platform diverifikasi saat task;
     - konfirmasi tanggal lahir saat menerima undangan, dengan batas percobaan, **diajukan ke user** (PT-78), bukan diputuskan di ADR ini;
     - rilis hasil lengkap ke akun tertaut hanya setelah identitas peserta dicocokkan di lokasi layanan **diajukan ke user** (UP-87; bergantung PT-64, PT-66);
     - jumlah undangan aktif tidak melebihi jumlah peserta pesanan, kirim ulang dibatasi laju, templat tanpa teks bebas dari HR, dan nama peserta dikodekan sebagai teks (M-50, M-54).
   - Email undangan memuat pemberitahuan pemrosesan data (siapa mengirim data, tujuan, cara mengajukan hak subjek data); teks menunggu L-17 dan PT-76.
3. **Ringkasan hasil sebagai data sensitif bersyarat persetujuan** (perluasan ADR-012 butir 2) `[KEPUTUSAN-257]`:
   - Persetujuan per peserta, per perusahaan, per pesanan, dicatat append-only di `corporate_share_consent_record` (kelas Log) dengan versi teks; bawaan tidak berbagi; penarikan berlaku ke depan.
   - HR membaca ringkasan hanya lewat fungsi akses sensitif yang memeriksa persetujuan aktif pada saat baca, menulis E-05 sebelum data dikirim, dan mencatat penolakan sebagai hasil gagal.
   - Hanya akun pasien yang tertaut ke peserta yang dapat memberi atau menarik persetujuan.
   - Hasil lengkap tidak punya jalur baca untuk HR maupun admin Ruang Sehat.
   - **Invarian kanal turunan** (M-42) `[KEPUTUSAN-266]`: HR hanya menerima data yang berasal dari hasil (nilai, ringkasan, ketersediaan hasil, status tindak lanjut, agregat, atau baris tagihan yang bergantung pada hasil) untuk peserta yang persetujuannya aktif saat permintaan. Konsekuensinya:
     - rekap kehadiran tidak memuat status hasil, "perlu tindak lanjut", atau "jadwal ulang karena hasil";
     - rilis ini tidak menyediakan agregat hasil bagi HR; agregat yang ditambahkan kelak lewat CR hanya dihitung atas data yang memang terlihat HR dan tidak ditampilkan untuk kelompok di bawah ambang minimum;
     - baris invoice tidak menyebut peserta dan tidak dapat dikaitkan ke peserta tanpa persetujuan aktif;
     - BFF dan browser tidak menyimpan respons berisi ringkasan atau rekap di cache (`no-store`); ekspor dibangkitkan saat diminta dan tidak disimpan di server;
     - setiap kanal punya test negatif (US-1909 AC6, US-1912 AC5–AC6, US-1914 AC7–AC8).
   - Teks persetujuan menyatakan bahwa penarikan berlaku ke depan dan tidak menarik ekspor yang sudah diunduh HR.
4. **Enkripsi** (perluasan ADR-013 butir 3) `[KEPUTUSAN-258]`: wadah baru `corporate_participant_identity` (NIK peserta, bentuk tiga ADR-013 §4), `corporate_import_preview` (baris pratinjau impor), dan `corporate_result_summary` (isi ringkasan). HR hanya melihat 4 digit terakhir NIK.
5. **Minimisasi**: NIK hanya diterima bila paket menandai `requires_nik` (PT-66). Data yang dikirim ke rekanan pelaksana dibatasi data minimal setelah L-17 dijawab, dan dicatat E-17 (ADR-013 butir 7, ADR-014 butir 9).
6. **Impor berkas CSV/XLSX** (perluasan ADR-018) `[KEPUTUSAN-256]`:
   - unggah lewat upload slot privat; validasi isi berkas, bukan ekstensi atau header `Content-Type`; batas ukuran dan baris PB-23; berkas terenkripsi atau terkunci password ditolak; pembacaan XLSX dibatasi sumber dayanya;
   - diproses dua langkah: pratinjau validasi per baris (terenkripsi, kelas Operasional berumur), lalu impor baris valid setelah HR mengonfirmasi;
   - berkas asli dan baris pratinjau dihapus setelah impor, pembatalan, atau kedaluwarsa; log aplikasi tidak memuat isi baris; E-18 mencatat jumlah, bukan isi;
   - isi sel yang dapat ditafsirkan sebagai rumus diperlakukan sebagai teks, dan karakter awal `=`, `+`, `-`, `@`, tab, CR, dan LF dinetralkan di **semua** ekspor CSV (rekap, backoffice, portal) `[SRC-407]` (M-54, memperluas M-18);
   - kolom di luar skema dibuang saat pratinjau dan tidak pernah disimpan (minimisasi, Pasal 16 ayat (2) huruf a `[SRC-440]`);
   - pengerasan XLSX `[KEPUTUSAN-269]` (M-53, M-55): penguraian di worker dengan batas waktu dan memori, bukan di proses `api`; batas ukuran setelah dekompresi, jumlah entri, dan rasio kompresi diperiksa sebelum mengurai `[SRC-409]`; pemrosesan DTD dimatikan `[SRC-405]` `[SRC-406]`; `.xlsm`, wadah OLE, dan entri `vbaProject.bin` ditolak; berkas mentah disimpan di bucket impor tanpa versi objek dengan aturan kedaluwarsa siklus hidup, dikecualikan dari backup object storage atau berumur sama; pesan galat per baris tidak menggemakan isi sel;
   - pustaka pembaca XLSX diverifikasi di registry resmi saat task (anti-halu §5), belum dipilih.
7. **Subjek data audit**: event yang menyangkut peserta sebelum tertaut memakai `corporate_participant` sebagai subjek; setelah tertaut, `care_recipient` (perluasan B3).

## Alternatif yang ditolak

- **Menyimpan peserta langsung di `care_recipient` akun pasien yang emailnya cocok**: HR dapat menautkan data ke akun orang lain karena salah ketik atau sengaja; peserta kehilangan kendali atas penautan (RT-40).
- **Akun pasien dibuat otomatis dari unggahan HR**: akun tercipta tanpa persetujuan US-104 dari subjeknya, bertentangan dengan US-101 AC4 dan ADR-011 butir 6.
- **RLS untuk tabel korporat**: konsisten dengan penolakan ADR-012 untuk database Ruang Sehat; satu pesanan korporat juga melibatkan rekanan dan pasien, sehingga konteks satu tenant tidak cukup.
- **Persetujuan berbagi tingkat perusahaan (sekali untuk semua pesanan)**: peserta tidak dapat memilih per layanan; ringkasan vaksinasi dan MCU berbeda sifatnya (PT-65).
- **Menyimpan berkas impor asli untuk audit**: menambah salinan data pribadi tanpa kebutuhan; jumlah dan hasil impor cukup dicatat E-18.
- **Persetujuan berbagi dicatat di `consent_record` pasien yang sudah ada**: ruang lingkup (perusahaan dan pesanan) tidak tercakup struktur itu; tabel terpisah dipakai dengan pola yang sama.

## Konsekuensi

- Modul kritis baru: otorisasi tenant perusahaan, fungsi akses ringkasan, impor data peserta.
- DPIA (BR-110) mencakup data karyawan dan ringkasan hasil, dan diusulkan menjadi syarat gerbang G-26 (data peserta nyata pertama), karena MCU massal dapat memenuhi dua pemicu Pasal 34 ayat (2) huruf b–c (data spesifik, skala besar) `[SRC-440]`.
- Kanal hak subjek data bagi peserta yang tidak tertaut (PT-76) dan aturan peserta anak (PT-77) belum ada; keduanya syarat sebelum data peserta nyata diproses.
- Bila user menolak UP-83 atau PT-78/UP-87, salah tautan dicatat sebagai risiko sisa yang diterima user (KOR-12).
- Retensi tabel baru mengikuti PT-24; data peserta yang tidak pernah menerima undangan menunggu PT-71.
- NFR-SEC-08 dan ADR-018 direvisi untuk CSV/XLSX.
- Pemrosesan data peserta nyata dan penayangan ringkasan untuk HR tidak dijalankan sebelum L-17 dan L-18 dijawab (gerbang G-26 usulan); pembangunan dengan data uji tetap dapat berjalan.

## Adendum 2026-12-08: pratinjau impor tidak disimpan (KEPUTUSAN-1579)

Berlaku untuk butir 4 (wadah `corporate_import_preview`) dan butir 6 (pratinjau terenkripsi kelas Operasional, upload slot) untuk impor CSV (CR-051 P5, US-1907):

- Pratinjau tidak disimpan di server. Server menghitung rencana impor dan mengembalikan `preview_version` (sha256 rencana) beserta status dan kode galat per baris, tanpa menggemakan isi sel.
- Saat HR mengonfirmasi, berkas yang sama dikirim ulang; server menghitung ulang rencana di dalam transaksi dan menolak dengan 409 `3132` bila hasilnya berbeda dari `preview_version`.
- Akibatnya tabel `participant_import_row`, kolom status pratinjau, wadah kunci `corporate_import_preview`, dan pekerja kedaluwarsa pratinjau tidak dibangun. Yang disimpan hanya `participant_import_batch` (kelas L: jumlah, grup tujuan, digest permintaan; tanpa isi baris dan tanpa nama berkas).
- Berkas CSV dikirim langsung lewat BFF (batas 2 MiB) dan tidak pernah ditulis ke object storage, sehingga upload slot tidak dipakai untuk CSV. Impor XLSX (KEPUTUSAN-720) tetap mengikuti butir 6 asli bila dibangun.
- Alasan: tidak ada salinan data pribadi yang tersimpan sementara (minimisasi), tanpa wadah kunci dan tanpa pekerja kedaluwarsa. Review DBA, keamanan, dan kode 2026-12-08 menyetujui.

## Adendum 2026-12-08: peran HR di dalam tenant, Super Admin HR (CR-054 paket 2, usulan)

Status: Diusulkan (menunggu review T1 dan persetujuan orkestrator). Memperluas butir 1 (relasi "tenant perusahaan") dengan peran di dalam tenant. Fakta bisnis seluruhnya dari pemilik: KEPUTUSAN-1473, KEPUTUSAN-1586 (Q1), KEPUTUSAN-1587 (Q2), jawaban Q3–Q5 `[USER]` Telegram 2026-12-08 (10:02, 10:17, 10:48 UTC "A").

1. **Peran keanggotaan.** `corporate_member.member_role` bernilai `hr` atau `super_admin` (CHECK, bawaan `hr`). Peran melekat pada keanggotaan, bukan akun, sehingga ikut tenant dan hilang bersama pencabutan keanggotaan. Super Admin boleh lebih dari satu.
2. **Super Admin awal** (Q1): HR pendaftar untuk perusahaan daftar sendiri, HR pertama yang diundang untuk perusahaan dibuatkan Verifikator (keduanya di transaksi pembuatan), dan untuk perusahaan yang sudah ada saat migrasi: HR aktif terlama (akun `active`, keanggotaan hidup, urut `recorded_at`, lalu `id`). Bila perusahaan tidak punya HR aktif, dipilih keanggotaan hidup terlama yang akunnya belum nonaktif (pendaftar/undangan pertama yang belum aktivasi), agar tidak ada perusahaan tanpa Super Admin sejak awal (usulan KEPUTUSAN, tafsir teknis atas Q1 butir 1–2).
3. **Kebijakan.** Endpoint undang HR, nonaktifkan HR, ubah peran, dan ubah alamat/telepon kantor memakai kebijakan baru `Policy::corporate_super_admin()` di crate `authz`: perusahaan Aktif dan peran keanggotaan sesi `super_admin`; HR biasa ditolak middleware `403` `2003` dan tercatat di security log. Peran dibaca bersama keanggotaan di setiap permintaan (tanpa cache, sama dengan butir 1). Endpoint lain tetap `corporate_hr`: HR biasa memakai semua menu kerja, daftar anggota HR, dan Profil perusahaan baca-saja (Q2).
4. **Pemeriksaan ulang di transaksi berkunci.** Use case undang, nonaktifkan, dan ubah peran mengunci `corporate_member` (pola KEPUTUSAN-290, `lock_members`), membaca ulang daftar HR beserta peran, lalu memeriksa aturan murni: pemanggil masih HR aktif **dan** Super Admin; penonaktifan atau penurunan tidak menyisakan nol Super Admin aktif (akun `active`) di perusahaan itu (`409` `3134`); peran yang sama ditolak `422`. Dua Super Admin yang saling menurunkan bersamaan diserialkan kunci tabel: yang kedua tidak lagi Super Admin dan ditolak `403`. Super Admin boleh menurunkan dirinya sendiri (mundur) asal bukan Super Admin aktif terakhir (Q2).
5. **Riwayat peran append-only.** Tabel baru `corporate_member_role_event` (T, `rs_app` S, I; trigger penolak UPDATE/DELETE/TRUNCATE) mencatat setiap pemberian Super Admin saat keanggotaan dibuat, backfill migrasi, pengangkatan, penurunan, dan mundur, dengan peran sebelum/sesudah, kode alasan, aktor, dan FK komposit ke keanggotaan (keanggotaan, akun, perusahaan sama). Audit: E-11 `corporate_member_role_changed` (objek akun HR, tenant = perusahaan; nilai sebelum/sesudah hanya kode peran), tanpa email atau nama.
6. **Ubah alamat dan telepon kantor** (Q4) oleh Super Admin langsung berlaku: `PATCH /v1/corporate/company-profile/contact`, satu transaksi dengan kunci baris perusahaan, E-10 `corporate_client_contact_changed` (kebijakan audit teks yang sama dengan koreksi, KEPUTUSAN-416), dan baris `corporate_client_contact_change` (T) berisi nilai sebelumnya. Aturan J3 pemulihan akses (ADR-032 butir 7.3, KEPUTUSAN-918) membaca tabel ini juga: nomor kantor yang diubah Super Admin dalam 30 hari terakhir tidak dipakai untuk telepon balik (penjaga KEPUTUSAN-930 diperluas). Invoice yang sudah terbit tidak berubah karena menyalin data saat terbit (KEPUTUSAN-1323). Tambahan 2026-12-09 (KEPUTUSAN-1618, TD-605): di transaksi yang sama, email templat statis `corporate_office_contact_changed` dijadwalkan ke semua HR aktif perusahaan termasuk pengubah (`notification::enqueue_corporate`, dedupe per baris perubahan dan akun), tanpa alamat, telepon, nama perusahaan, NIB, atau NPWP; isian tanpa perubahan ditolak `422` tanpa email.
7. **Belum di adendum ini (Bagian B, paket berikutnya):** pengajuan perubahan nama badan usaha, NIB, dan NPWP dengan dokumen baru yang diperiksa Verifikator (Q4), penetapan Super Admin baru oleh Verifikator lewat pemulihan akses (Q3), dan email ke semua HR aktif untuk perubahan data perusahaan dan peran.

Konsekuensi: `CorporateScope` membawa peran; test isolasi dan penolakan peran wajib untuk setiap endpoint Super Admin. ADR-032 butir 7.3 J1 tetap memakai konfirmasi dari semua HR aktif (Q5). Nomor kantor yang diubah Super Admin lebih dari 30 hari lalu dipakai J3 walau tidak diperiksa Verifikator; ini konsekuensi Q4 dan dilaporkan ke pemilik.

## Adendum 2026-12-09: perubahan data legal dan penetapan Super Admin oleh Verifikator (CR-054 paket 2 Bagian B, usulan)

Status: Diusulkan (menunggu review T1 dan persetujuan orkestrator). Melanjutkan butir 7 adendum 2026-12-08. Fakta bisnis dari pemilik: Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600, Q5 KEPUTUSAN-1601. Migrasi `20261209100000_corporate_legal_change.sql`, kode respons baru `3135`.

1. **Pengajuan perubahan data legal** (Q4). Super Admin HR perusahaan Aktif mengajukan nama badan usaha, NIB, dan/atau NPWP baru dengan 1–3 dokumen pendukung (satu per jenis `nib`, `npwp`, `authority_proof`; slot unggah tujuan `CorporateDocument`, ADR-018). `POST /v1/corporate/company-profile/legal-change-upload-slots` dan `POST /v1/corporate/company-profile/legal-change-requests` memakai `Policy::corporate_super_admin()`. Hanya field yang benar-benar berbeda yang disimpan; tanpa perubahan `422` `no_change`. Di transaksi: baris `corporate_client` dikunci `FOR UPDATE` (status wajib Aktif), peran pemanggil dibaca ulang, lalu satu pengajuan terbuka per perusahaan (`409` `3135`). Tabel T `corporate_legal_change_request` dan `corporate_legal_change_document`; status diturunkan dari keberadaan baris keputusan. E-10 `corporate_legal_change_requested`.
2. **Selama menunggu.** Perusahaan tetap Aktif dan data lama tetap berlaku. Profil perusahaan (`GET /v1/corporate/company-profile`) memuat `legal_change_request` terbaru untuk semua HR perusahaan: status, nilai baru (NPWP tersamar), waktu, dan alasan penolakan.
3. **Keputusan Verifikator.** Antrean `GET /backoffice/v1/corporate-legal-change-requests` (terlama dulu, tanpa NIB/NPWP), detail berisi nilai lama dan baru lengkap serta dokumen lewat URL bertanda tangan (setiap pembukaan dicatat E-05, objek `corporate_client_detail` dengan tenant = objek = perusahaan), setujui/tolak beralasan (daftar alasan verifikasi perusahaan yang sudah ada). Keputusan pertama menang (`uq (request_id)`, kedua `409` `3005`). Persetujuan memperbarui `corporate_client` di transaksi yang sama, menolak bila NIB baru sudah dipakai perusahaan Aktif lain (`409` `3116`), dan menyimpan nilai lama (nama; NIB/NPWP 4 digit) di `corporate_legal_change_decision`. Invoice yang sudah terbit tidak berubah (salinan saat terbit, KEPUTUSAN-1323). E-10 `corporate_legal_change_approved` atau `corporate_legal_change_rejected`, ditambah `corporate_client_legal_data_changed` saat disetujui (NIB/NPWP hanya 4 digit).
4. **Pemisahan tugas.** Verifikator yang email akunnya sama (dinormalisasi) dengan HR pengaju atau HR yang akan ditetapkan ditolak `409` `3117` tanpa efek; detail menandai `can_decide = false`.
5. **Penetapan Super Admin oleh Verifikator** (Q3). Alur mandiri di Back Office, bukan bagian permintaan pemulihan akses: cari perusahaan dengan NIB persis, buka daftar HR (email tersamar, E-05), pilih HR biasa yang akunnya aktif, pilih alasan, unggah bukti kewenangan (slot `CorporateDocument` milik akun Verifikator), tetapkan. Tabel T `corporate_super_admin_assignment` (lapis DB `ck_corp_sa_assign_not_self`), riwayat peran alasan baru `verifier_assigned` (`hr → super_admin`, pelaku wajib), E-11 `corporate_member_role_changed`. Super Admin lama tidak diturunkan.
6. **Email** (Q4, Q5). Pengajuan diputuskan (setuju/tolak) dan Super Admin ditetapkan: email ke semua HR aktif perusahaan lewat outbox notifikasi. Isi statis tanpa NPWP, NIB, atau nama badan usaha; teks menunggu persetujuan pemilik. Email untuk perubahan alamat/telepon kantor tidak termasuk (belum diputuskan pemilik).

Konsekuensi: endpoint HR baru masuk harness isolasi; endpoint Back Office memakai `policy::verifier`. Daftar alasan penetapan dan dokumen wajib per field menunggu keputusan pemilik.

Tambahan 2026-12-21 (CR-054 penuntasan, TD-605 sisa; KEPUTUSAN-1970): ubah peran oleh Super Admin HR (`PUT /v1/corporate/members/{corporate_member_id}/role`: dijadikan Super Admin, dicabut, mundur) menjadwalkan email templat statis `corporate_member_role_changed` ke semua HR aktif perusahaan, termasuk pengubah dan HR yang perannya berubah, di transaksi ubah peran yang sama (`notification::enqueue_corporate`, dedupe per baris `corporate_member_role_event` dan akun). Isi tanpa nama, email, arah perubahan, nama perusahaan, NIB, atau NPWP; teks DRAF (TD-420). Penolakan (`403`, `404`, `409` `3134`, `422`) tidak mengirim email. Undangan "Jadikan Super Admin HR" tidak memicu email ini (penerima belum aktif; undangan sudah bersurel aktivasi).

## Adendum 2026-12-29: rilis hasil lengkap peserta hanya ke identitas terverifikasi yang cocok (temuan keamanan P-1, TD-2849, KEPUTUSAN-3993–3998)

Konteks: penautan peserta ke akun pasien bersyarat email snapshot, dan email itu diisi atau diimpor HR. Tanpa syarat tambahan HR dapat memasang emailnya sendiri untuk karyawan, menerima undangan, lalu menerima hasil lengkap karyawan (melanggar butir 3).

1. **Gerbang rilis**: hasil lab lengkap peserta (US-1915) hanya dirilis ke akun tertaut yang identitasnya "Disetujui" (US-201) dengan nama lengkap (dinormalkan: huruf kecil, tanda baca menjadi spasi) dan tanggal lahir sama dengan baris snapshot peserta; dihitung ulang setiap pembacaan. Menerima undangan dengan identitas terverifikasi yang tidak cocok ditolak `409` `3136` tanpa penautan.
2. **Nilai yang disetujui dipaku** (review DBA k33 BLOKIR-1, review keamanan B-2): nama dan tanggal lahir terverifikasi dibaca dari salinan beku per permintaan verifikasi (`identity_verification_request_identity`, DD A2.5a), bukan dari profil saat ini, sehingga ubah profil selagi Menunggu lalu batal, atau ubah profil sebelum Verifikator memutuskan, tidak pernah menghasilkan identitas terverifikasi atas data orang lain.
3. **Peserta dianonimkan** (review DBA k33 BLOKIR-2, KEPUTUSAN-3963): pencocokan identitas diganti syarat penanda rilis per hasil (`lab_result_release_notice`, ditulis hanya saat syarat rilis lengkap terpenuhi); hasil tanpa penanda tetap ditahan (gagal-tertutup).

Konsekuensi: peserta tanpa identitas terverifikasi tidak menerima hasil sampai identitasnya disetujui (pertanyaan pemilik P-1a); salah ketik nama atau tanggal lahir oleh HR di snapshot beku menahan hasil sampai ditangani Layanan Pelanggan (pertanyaan pemilik P-1b).
