# Butir perjanjian klinik rekanan untuk pembayaran korporat (CR-057)

> **Ini bukan naskah hukum.** Dokumen ini hanya daftar butir yang perlu diatur, disusun sebagai bahan bagi tim legal. Isinya tidak boleh ditandatangani, dikirim ke klinik, atau dipakai sebagai klausul apa adanya. Rumusan, struktur, pilihan bentuk hukum, dan keabsahan setiap klausul ditetapkan oleh tim legal. Fakta hukum yang belum dibuka sumber resminya ditulis `[TIDAK DIKETAHUI]` dan wajib dikonfirmasi legal.

Tanggal: 2026-12-09
Versi: 0.1 (CR-057 Paket 0)
Penyusun: Claude (persona Solution Architect dan Business Analyst), atas permintaan pemilik
Dasar:
- `[USER]` Q6 = B, Telegram 2026-12-09 12:36 UTC (KEPUTUSAN-1640): perjanjian klinik yang sudah ditandatangani menjadi prasyarat production pembayaran korporat, bersama konfirmasi DOKU (PT-36) dan konsultan pajak (PT-73). Pengembangan dan demo berjalan terus.
- ADR-036 (bagian "Prasyarat production"); PRD v1.5 draf PT-82; BRD v1.6 draf L-21.
- Keputusan pemilik CR-057 lain yang mengikat isi perjanjian: P1–P8 (KEPUTUSAN-1610, KEPUTUSAN-1619), Q1–Q5 (KEPUTUSAN-1622–1624, KEPUTUSAN-1637, KEPUTUSAN-1638).

## Cara membaca

Setiap butir memuat:
- **Tujuan**: alasan bisnis butir itu.
- **Yang perlu diatur**: pokok yang perlu ada di perjanjian, ditulis sebagai fakta sistem atau keputusan pemilik dengan labelnya.
- **Dasar regulasi**: hanya sumber yang benar-benar dibuka dan terdaftar di `docs/sources.md`. Kalau tidak ada, ditulis `[TIDAK DIKETAHUI]`.
- **Untuk diputuskan legal**: hal yang belum diketahui atau memerlukan pilihan hukum.

Para pihak yang dimaksud: PT. Arunika sebagai operator Ruang Sehat `[DOK: 02-brd.md L-21]` dan klinik rekanan pelaksana layanan korporat. DOKU adalah penyedia payment gateway dan bukan pihak dalam perjanjian ini. Perjanjian dengan perusahaan klien (juga disebut di PT-82) di luar cakupan dokumen ini.

Cakupan: pesanan layanan korporat (vaksinasi, MCU, lab massal) yang dipesan HR lewat web korporat dan dibayar lewat payment gateway dengan pembagian dana otomatis ke rekening klinik `[DOK: adr/ADR-036 butir 1]`.

---

## 1. Kuasa penerbitan invoice atas nama klinik

**Tujuan.** Pemilik memutuskan satu invoice untuk dan atas nama klinik, dengan margin Ruang Sehat dirinci, dan satu invoice hanya untuk satu klinik `[USER]` P2, P7 (KEPUTUSAN-1610, KEPUTUSAN-1619). PT. Arunika menerbitkan dokumen itu lewat sistemnya, sehingga perlu dasar dari klinik.

**Yang perlu diatur.**
- Klinik memberi kewenangan kepada PT. Arunika untuk menerbitkan invoice atas nama klinik bagi pesanan korporat yang dilaksanakan klinik itu, dan menagihkannya lewat payment gateway.
- Isi invoice yang diterbitkan sistem `[DOK: adr/ADR-036 butir 3]`:
  - identitas klinik sebagai penyedia jasa dan penerbit (nama badan, alamat, NPWP bila ada);
  - Ruang Sehat sebagai platform dan penagih lewat payment gateway;
  - baris layanan (harga klinik per peserta × jumlah ditagih), baris "Biaya platform Ruang Sehat", PPN per pihak atau label "Dibebaskan", total;
  - keterangan "Dokumen ini bukan Faktur Pajak";
  - tanpa rekening tujuan, karena pembayaran hanya lewat menu Tagihan.
- Klinik menjamin kebenaran data identitas dan pajaknya (nama badan, alamat, status PKP, NPWP), dan wajib memberi tahu perubahan sebelum berlaku. Pengaturan pajak diisi tim Keuangan Ruang Sehat dan berlaku-mulai; pesanan yang sudah dikonfirmasi memakai pengaturan saat konfirmasi `[DOK: 03-prd.md US-1926 AC1, AC2]`.
- Faktur pajak: aplikasi tidak menerbitkan faktur pajak DJP `[USER]` P8. Klinik yang PKP menerbitkan faktur pajaknya sendiri di luar aplikasi, lalu menyerahkan nomornya ke tim Keuangan Ruang Sehat untuk dicatat di Back Office dan ditampilkan di invoice `[USER]` Q4 = A (KEPUTUSAN-1637).

**Dasar regulasi.**
- Pengusaha Kena Pajak wajib membuat Faktur Pajak untuk penyerahan Jasa Kena Pajak; faktur dibuat saat penyerahan, atau saat pembayaran diterima bila pembayaran mendahului penyerahan; isi paling sedikit huruf a–g, antara lain identitas dan NPWP penyerah dan penerima jasa serta nama dan tanda tangan yang berhak `[SRC-1949]` (UU 42/2009 Pasal 13 ayat (1), (1a), (5)).
- Status PPN jasa pelayanan kesehatan medis `[TIDAK DIKETAHUI]` (teks UU 7/2021 dan PP 49/2022 tidak terbaca, `docs/sources.md` "Pencarian tanpa hasil" 2026-12-09; PT-73).

**Untuk diputuskan legal.**
- Bentuk hukum kewenangan (pemberian kuasa, penunjukan agen penagihan, atau bentuk lain) dan kedudukan PT. Arunika sebagai penagih `[TIDAK DIKETAHUI]` (L-21).
- Penomoran invoice (per klinik atau global) dan tanda tangan `[TIDAK DIKETAHUI]` (PT-73, konsultan pajak).
- Tenggat dan cara klinik menyerahkan nomor faktur pajak, serta akibat bila terlambat `[TIDAK DIKETAHUI]`.
- Tanggung jawab bila invoice memuat data klinik yang salah karena data dari klinik keliru `[TIDAK DIKETAHUI]`.

## 2. Persetujuan harga rekanan terlihat oleh perusahaan

**Tujuan.** Karena margin dirinci, harga klinik terlihat oleh perusahaan pemesan. Ini pengecualian korporat dari aturan umum yang menyembunyikan harga rekanan `[DOK: 03-prd.md AB-13]`.

**Yang perlu diatur.**
- Klinik menyetujui bahwa harga klinik per peserta tampil kepada perusahaan pemesan di ringkasan konfirmasi pesanan dan di invoice, bersama baris biaya platform Ruang Sehat `[USER]` P2, Q3 = A (KEPUTUSAN-1624). Katalog layanan tetap menampilkan satu angka.
- Keterbukaan itu hanya kepada perusahaan pemesan; harga klinik tidak ditampilkan kepada klinik lain atau publik.
- Harga klinik dicatat staf Ruang Sehat di Back Office `[DOK: backlog.md US-1905, KEPUTUSAN-547]`. Harga dikunci saat HR mengonfirmasi pesanan, sehingga perubahan harga sesudahnya tidak mengubah pesanan dan invoice yang sudah ada `[DOK: 03-prd.md AB-81]`.
- Margin korporat dihitung dari harga klinik; bila klinik tidak punya aturan margin tersendiri, berlaku margin default 5% `[DOK: backlog.md US-1905, KEPUTUSAN-1310]`.

**Dasar regulasi.** `[TIDAK DIKETAHUI]`: tidak ada sumber regulasi terbuka tentang keterbukaan harga jasa kesehatan kepada pembeli korporat.

**Untuk diputuskan legal.**
- Cara klinik menyetujui daftar harga dan perubahannya (lampiran, pemberitahuan tertulis, tenggat) `[TIDAK DIKETAHUI]`.
- Kewajiban kerahasiaan perusahaan klien atas harga klinik (diatur di perjanjian dengan perusahaan klien) `[TIDAK DIKETAHUI]`.
- Margin B2B (L-13) `[TIDAK DIKETAHUI]`.

## 3. Potongan MDR QRIS dari bagian klinik

**Tujuan.** Pemilik memutuskan MDR QRIS ditanggung klinik dan dipotong dari bagian klinik; HR tidak dikenai biaya metode QRIS; perjanjian klinik wajib memuat potongan ini `[USER]` Q1 = B (KEPUTUSAN-1622).

**Yang perlu diatur.**
- Rumus bagian klinik yang dikirim lewat pembagian dana: (harga klinik per peserta × jumlah ditagih) + PPN bagian klinik − MDR QRIS terkonfigurasi, dengan potongan MDR hanya bila HR membayar dengan QRIS `[DOK: adr/ADR-036 butir 1]`.
- MDR QRIS terkonfigurasi adalah tarif QRIS segmen korporat yang diatur tim Keuangan Ruang Sehat atas total invoice, dibulatkan ke rupiah penuh setengah ke atas. Selisih antara tarif terkonfigurasi dan MDR aktual yang dipotong DOKU menjadi bagian atau beban Ruang Sehat, bukan klinik `[DOK: adr/ADR-036 butir 1]`.
- Untuk metode selain QRIS (virtual account, kartu kredit), biaya metode dibayar perusahaan di atas nominal invoice dan tidak memotong bagian klinik `[USER]` P4 `[DOK: adr/ADR-036 butir 5]`.
- Pemberitahuan kepada klinik bila tarif QRIS terkonfigurasi berubah; pesanan dan percobaan pembayaran yang sudah dibuat tetap memakai tarif terkuncinya `[DOK: 03-prd.md US-1927 AC1]`.

**Dasar regulasi.**
- "biaya MDR ini ditanggung oleh merchant dan tidak boleh dibebankan kepada konsumen"; tarif per kategori usaha tanpa kategori khusus kesehatan `[SRC-24]`.
- Siapa yang berkedudukan sebagai "merchant" dalam model ini (Ruang Sehat sebagai Aggregator Merchant DOKU `[SRC-1946]` atau klinik), dan apakah perusahaan pembayar termasuk "konsumen" dalam pengertian BI, `[TIDAK DIKETAHUI]` (legal, PT-36).

**Untuk diputuskan legal.**
- Tenggat pemberitahuan perubahan tarif dan hak klinik bila tidak setuju `[TIDAK DIKETAHUI]`.

## 4. Rekening settlement dan dokumen kepemilikan

**Tujuan.** Bagian klinik dikirim langsung oleh payment gateway ke rekening klinik, sehingga PT. Arunika tidak menampung dana rekanan pada jalur normal `[USER]` P1 `[DOK: 02-brd.md BR-041]`.

**Yang perlu diatur.**
- Klinik menunjuk satu rekening settlement atas nama badan klinik. Nama pemilik yang berbeda dari nama badan klinik hanya dapat dipakai dengan alasan yang dicatat Verifikator `[DOK: 03-prd.md US-1923 AC4]`.
- Rekening didaftarkan di DOKU Back Office dan baru dapat dipakai sebagai tujuan pembagian setelah berstatus Verified `[SRC-1946]`; di Ruang Sehat rekening baru aktif setelah diperiksa orang kedua yang bukan pemasuk data `[DOK: 03-prd.md US-1923 AC1–AC3]`.
- Penggantian rekening hanya atas permintaan tertulis pihak berwenang klinik, melalui pemeriksaan yang sama; percobaan pembayaran yang sudah dibuat tetap memakai rekening lama `[DOK: 03-prd.md US-1923 AC5]`.
- Pembagian dihitung dari Net Settlement (nominal dikurangi biaya DOKU) `[SRC-1946]`. Sistem tidak membuat pembayaran bila bagian klinik tidak muat dalam Net Settlement atau klinik belum punya rekening aktif `[DOK: adr/ADR-036 butir 2]`.
- Jadwal penerimaan dana oleh klinik mengikuti jadwal settlement DOKU `[TIDAK DIKETAHUI]` (PT-36).

**Dasar regulasi.** `[TIDAK DIKETAHUI]` untuk syarat rekening tujuan milik badan lain dalam fitur split DOKU (PT-36).

**Untuk diputuskan legal dan Keuangan.**
- Jenis dokumen kepemilikan rekening yang wajib diserahkan klinik `[TIDAK DIKETAHUI]` (PT-82).
- Tanggung jawab bila dana terkirim ke rekening yang didaftarkan klinik tetapi ternyata salah `[TIDAK DIKETAHUI]`.

## 5. Kasus manual sesudah bayar dan penutupan manual pesanan

**Tujuan.** Tidak ada pembatalan atau refund sesudah bayar di sistem; kasus khusus diselesaikan di luar aplikasi tetapi dicatat `[USER]` P6 (KEPUTUSAN-1619). Pesanan yang diselesaikan manual sesudah bayar dapat ditutup dengan status "Ditutup manual", wajib alasan, disetujui orang kedua yang bukan pengaju, tercatat audit, tanpa refund di sistem `[USER]` Q5 = A (KEPUTUSAN-1638).

**Yang perlu diatur.**
- Jenis kasus yang diselesaikan di luar aplikasi `[DOK: adr/ADR-036 butir 8]`: dana masuk dua kali, nominal berbeda, dana masuk sesudah pesanan dibatalkan, pembagian dana gagal sehingga bagian klinik mendarat di rekening PT. Arunika, dan penyelesaian sesudah bayar (misalnya layanan tidak dapat dilaksanakan).
- Pembagian dana yang salah didefinisikan tidak dijalankan dan seluruh dana masuk ke rekening utama `[SRC-1946]`. Untuk kasus ini perjanjian perlu mengatur kewajiban dan tenggat PT. Arunika meneruskan bagian klinik.
- Pesanan "Ditutup manual" tidak dijadwalkan; klinik diberi tahu lewat saluran penerusan pesanan dan menghentikan pelaksanaan `[DOK: 03-prd.md US-1925 AC6, AC9]`.
- Setiap penyelesaian dicatat dengan bukti dan disetujui orang kedua di Ruang Sehat `[DOK: 03-prd.md US-1925 AC1–AC2]`. Klinik perlu wajib menyerahkan bukti yang diminta (misalnya bukti pengembalian dana dari klinik).
- Bila refund lewat payment gateway dibuka kelak (lewat CR baru), refund atas transaksi yang dibagi akan memotong batch settlement berikutnya `[SRC-1948]`. Perjanjian perlu memuat kemungkinan itu atau menyatakannya di luar cakupan sampai CR tersebut.

**Dasar regulasi.**
- Bank Indonesia dapat menetapkan aspek prudensial bagi penyelenggara penunjang yang meneruskan pembayaran kepada penyedia barang/jasa, termasuk jangka waktu penampungan dana `[SRC-20]`. Penerapannya pada PT. Arunika untuk dana split gagal `[TIDAK DIKETAHUI]` (L-21).

**Untuk diputuskan legal.**
- Pihak penanggung setiap jenis kasus, termasuk pengembalian dana ke perusahaan bila layanan tidak dilaksanakan `[TIDAK DIKETAHUI]` (PT-82).
- Tenggat penerusan bagian klinik yang mendarat di PT. Arunika `[TIDAK DIKETAHUI]`.
- Mekanisme sengketa antara klinik dan PT. Arunika `[TIDAK DIKETAHUI]`.

## 6. Data dan kerahasiaan

**Tujuan.** Klinik menerima data pesanan dan peserta korporat, dan sebagian datanya data kesehatan. PT. Arunika menyimpan data rekening dan pajak klinik.

**Yang perlu diatur.**
- Data yang dikirim ke klinik: data pesanan dan data peserta menurut payload US-1917 `[TIDAK DIKETAHUI]` (PT-74, L-17); hasil pemeriksaan untuk perusahaan hanya ringkasan dengan persetujuan peserta `[DOK: 03-prd.md US-1913, US-1914]`.
- Peran masing-masing pihak (pengendali, pengendali bersama, atau prosesor) untuk tiap jenis data, karena undang-undang mensyaratkan perjanjian antar-pengendali yang memuat peran, tanggung jawab, dan hubungan, serta prosesor yang bertindak atas perintah pengendali `[SRC-15]` `[SRC-440]` (UU 27/2022 Pasal 18 ayat (2) huruf a, Pasal 51 ayat (1), (3), (5)). Penetapan peran `[TIDAK DIKETAHUI]` (L-17).
- Data kesehatan adalah data pribadi spesifik `[SRC-15]` (Pasal 4 ayat (2)); kewajiban keamanan dan kerahasiaan (Pasal 35–36) dan pemberitahuan kegagalan pelindungan paling lambat 3 × 24 jam (Pasal 46 ayat (1)) `[SRC-15]`.
- Lokasi data di Indonesia: kebijakan proyek mewajibkan data disimpan di Indonesia `[DOK: 00-project-brief.md]` (CR-007, PT-22); transfer ke luar wilayah hukum Indonesia bersyarat `[SRC-15]` (Pasal 56).
- Data rekening dan pajak klinik: nomor rekening disimpan terenkripsi dan hanya ditampilkan 4 digit terakhir; NPWP di audit trail hanya 4 digit terakhir `[DOK: 03-prd.md US-1923 AC1, US-1926 AC1]`.
- Kerahasiaan komersial: harga klinik hanya terbuka kepada perusahaan pemesan (butir 2).

**Dasar regulasi tambahan.** Kerahasiaan rekam medis menurut UU 17/2023 dan PP 28/2024 `[TIDAK DIKETAHUI]` (teks pasal tidak terbaca, `docs/sources.md` "Pencarian tanpa hasil" 2026-11-17).

**Untuk diputuskan legal.**
- Penetapan peran per jenis data dan isi perjanjian pemrosesan (L-17).
- Masa retensi data pesanan dan peserta di klinik `[TIDAK DIKETAHUI]`.

---

## Butir lain yang belum dibahas di sini

- Pajak penghasilan dan pemotongan pajak atas pembayaran ke klinik atau atas margin `[TIDAK DIKETAHUI]` (PT-73, PT-28).
- Bea meterai atas perjanjian itu sendiri `[TIDAK DIKETAHUI]` (yang dibuka hanya UU 10/2020 Pasal 3 ayat (2) huruf g, Pasal 5, dan Pasal 9 ayat (1) `[SRC-1950]`, tentang dokumen yang menyatakan jumlah uang).
- Masa berlaku, pengakhiran, perubahan perjanjian, dan perlakuan pesanan berjalan saat perjanjian berakhir `[TIDAK DIKETAHUI]`.

## Catatan untuk tim produk (bukan bahan legal)

- Gerbang production G-25 mensyaratkan perjanjian yang ditandatangani `[USER]` Q6 = B. Penanda status perjanjian per klinik diputuskan (KEPUTUSAN-1641, keputusan teknis, dibangun di Paket 1A): Keuangan atau Super Admin menandai klinik yang perjanjian korporatnya berlaku, dan penjaga pembayaran (ADR-036 butir 2) menolak pembayaran invoice klinik yang belum ditandai. Usulan ini dibawa ke orkestrator sebagai keputusan terpisah.
