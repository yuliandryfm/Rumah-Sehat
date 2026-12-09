# ADR-036: Pembayaran invoice korporat lewat DOKU dengan split settlement ke klinik rekanan, invoice atas nama klinik

Status: **Diterima untuk butir kebijakan yang sudah dijawab pemilik** (P1–P8 `[KEPUTUSAN-1610]` `[KEPUTUSAN-1619]`, Q1–Q3 `[KEPUTUSAN-1622]`–`[KEPUTUSAN-1624]`, Q4 `[KEPUTUSAN-1637]`, Q5 `[KEPUTUSAN-1638]`, Q6 `[KEPUTUSAN-1640]`): butir 1, 3, 4, 5, 8 (penutupan manual pesanan), dan 11 bagian kebijakannya, serta prasyarat production. **Butir rancangan teknis** (2, 6–10, 12) berstatus Diusulkan sampai review T1 (code-reviewer, keamanan, DBA) di paket implementasinya. Seluruh ADR baru boleh dipakai di production setelah prasyarat production (bagian akhir) terpenuhi.
Mengubah: ADR-029 (sebagian digantikan: butir 3 dan 5 tidak berlaku untuk korporat, butir 4 diubah titik posting jurnalnya, butir 6 dijawab dengan model split), ADR-015 (konteks pengecualian korporat dicabut, akun jurnal korporat ditambah, butir 8 diberi segmen korporat).
Memakai tanpa mengubah: ADR-033 (satu rute notifikasi DOKU), ADR-014 (event keluar ke rekanan), ADR-013 (enkripsi rekening), ADR-018 (berkas bukti), ADR-028 butir 1 (tenant perusahaan dan harness isolasi).
Tanggal: 2026-12-09 (CR-057 Paket 0)
Tingkat ketelitian: T1 (pembayaran, harga dan margin, jurnal, invoice B2B, isolasi tenant, migrasi)

## Ringkasan untuk user

HR membayar invoice dari menu Tagihan. HR memilih metode (virtual account, QRIS, atau kartu kredit), melihat biaya metodenya, lalu membayar lewat halaman DOKU. DOKU membagi uangnya otomatis: bagian klinik langsung ke rekening klinik, sisanya (margin dan pajak bagian Ruang Sehat) ke rekening Ruang Sehat. Invoice diterbitkan atas nama klinik, merinci harga klinik dan biaya platform Ruang Sehat, dan tidak lagi memuat rekening tujuan. Transfer manual tidak dipakai lagi untuk korporat. Fitur ini baru boleh aktif di production setelah DOKU mengonfirmasi tertulis kemampuan split, konsultan pajak menyetujui format invoice, dan perjanjian dengan klinik ditandatangani.

## Konteks

- Pemilik membalik keputusan "tanpa payment gateway" untuk korporat `[DOK: adr/ADR-029-invoice-b2b-tanpa-payment-gateway.md butir 5]`:
  - CR-057 diajukan `[USER]` Telegram 2026-12-09 03:34 UTC; story invoice dan pembayaran di web korporat diperintahkan dikerjakan `[USER]` Telegram 2026-12-09 11:58 UTC;
  - P1: dana dibagi otomatis oleh payment gateway, bagian klinik ke rekening klinik dan margin ke Ruang Sehat; P2: satu invoice untuk dan atas nama klinik, margin dirinci; P3: metode VA, QRIS, kartu kredit `[USER]` `[KEPUTUSAN-1610]`;
  - P4: biaya metode ditambahkan saat HR memilih metode, nominal invoice tetap; P5: transfer manual dihapus; P6: tidak ada pembatalan sesudah bayar di sistem, kasus khusus diselesaikan manual tetapi dicatat; P7: satu invoice untuk satu klinik; P8: pengaturan pajak dapat diisi, aplikasi tidak menerbitkan faktur pajak DJP `[USER]` `[KEPUTUSAN-1619]`;
  - Q1 = B: MDR QRIS ditanggung klinik dan dipotong dari bagian klinik (pola AB-12), HR tidak dikenai biaya metode QRIS, dan perjanjian klinik wajib memuat potongan ini `[USER]` Telegram 2026-12-09 09:40 UTC `[KEPUTUSAN-1622]`;
  - Q2 = A: instruksi pembayaran berlaku selama yang diizinkan DOKU dan tidak pernah melewati jatuh tempo invoice `[USER]` Telegram 2026-12-09 09:50 UTC `[KEPUTUSAN-1623]`;
  - Q3 = A: ringkasan konfirmasi pesanan merinci harga klinik dan margin, sama dengan invoice (keduanya dari harga yang dikunci di saat yang sama); katalog tetap satu angka `[USER]` Telegram 2026-12-09 12:00 UTC `[KEPUTUSAN-1624]`;
  - Q4 = A: nomor faktur pajak klinik dimasukkan tim Keuangan Ruang Sehat di Back Office pada rilis pertama; input oleh admin klinik lewat portal rekanan menyusul di rilis berikutnya (backlog, Could) `[USER]` Telegram 2026-12-09 12:23 UTC `[KEPUTUSAN-1637]`;
  - Q5 = A: Keuangan boleh menutup pesanan korporat yang diselesaikan manual sesudah bayar dengan status baru "Ditutup manual"; wajib alasan, disetujui orang kedua yang bukan pengaju, tercatat di audit trail; tanpa refund di sistem `[USER]` Telegram 2026-12-09 12:34 UTC `[KEPUTUSAN-1638]`;
  - Q6 = B: perjanjian klinik yang sudah ditandatangani menjadi prasyarat production pembayaran korporat, bersama konfirmasi DOKU (PT-36) dan konsultan pajak; pengembangan dan demo berjalan terus. Daftar butir klausul untuk tim legal disusun di `docs/cr057-butir-perjanjian-klinik.md` (bukan naskah hukum) `[USER]` Telegram 2026-12-09 12:36 UTC `[KEPUTUSAN-1640]`.
- Model ini selaras dengan BR-041 dan AB-21: PT. Arunika tidak menampung bagian rekanan `[DOK: 02-brd.md BR-041]`. Risiko opsi a ADR-029 (meneruskan dana rekanan, aspek prudensial BI `[SRC-20]`) dengan begitu tidak muncul di jalur normal.
- Kemampuan DOKU yang relevan (dokumentasi resmi, dibuka 2026-12-09):
  - split hanya untuk Aggregator Merchant ("This feature only works for Aggregator Merchant"); rekening tujuan dibuat di Back Office dan ID-nya dipakai setelah berstatus Verified; objek `additional_info.settlement` berisi `bank_account_settlement_id`, `value`, `type` (`FIX`, `PERCENTAGE`); hanya untuk Checkout dan Direct API; dihitung dari Net Settlement (nominal pesanan dikurangi biaya DOKU); paling banyak 8 `bank_account_settlement_id` per transaksi (halaman itu sendiri meminta konfirmasi engineering); split yang salah didefinisikan tidak dijalankan dan dana masuk ke rekening utama; split transaksi yang belum di-batch dapat diedit atau dibatalkan `[SRC-1946]`;
  - halaman panduan menyebut maksimal 10 rekening tujuan, dan refund atas transaksi ber-split memotong batch berikutnya `[SRC-1948]` (angka 8 dan 10 berbeda, dikonfirmasi lewat PT-36);
  - Checkout: `payment.payment_method_types` membatasi metode yang tampil (contoh `QRIS`, `CREDIT_CARD`, `VIRTUAL_ACCOUNT_*`), `payment.payment_due_date` dalam menit dengan bawaan 60 menit ("Max Length: 6" adalah panjang isian, bukan durasi maksimum) `[SRC-1947]`; `order.invoice_number` paling panjang 30 karakter bila kanal kartu kredit aktif `[SRC-1124]` `[SRC-1947]`; idempotensi lewat Request-Id `[SRC-1125]`; cek status `[SRC-1129]`;
  - Payment Link hanya dibuat lewat Dashboard, Juragan DOKU, atau WhatsApp (pembuatan lewat API tidak disebut) `[SRC-1952]`; Sub Account adalah wadah saldo per pihak `[SRC-1951]`; VA bawaan *closed amount*, masa berlaku maksimum, batas nominal, dan biaya tidak disebut `[SRC-1953]`.
- Regulasi:
  - Pengusaha Kena Pajak wajib membuat Faktur Pajak untuk penyerahan Jasa Kena Pajak; faktur dibuat saat penyerahan atau saat pembayaran diterima bila pembayaran mendahului penyerahan; isi paling sedikit huruf a–g (antara lain nama, alamat, NPWP penyerah dan penerima jasa, kode dan nomor seri faktur, nama dan tanda tangan yang berhak) `[SRC-1949]` (UU 42/2009 Pasal 13 ayat (1), (1a), (5), (9));
  - status PPN jasa pelayanan kesehatan medis dan rincian pemberi jasanya `[TIDAK DIKETAHUI]` (teks UU 7/2021 dan PP 49/2022 tidak terbaca di riset ini, lihat "Pencarian tanpa hasil" di `docs/sources.md`); dijawab konsultan pajak (PT-73);
  - MDR QRIS tidak boleh dibebankan ke konsumen `[SRC-24]`; dengan Q1 = B, HR memang tidak dikenai biaya metode QRIS;
  - dokumen yang menyatakan jumlah uang lebih dari Rp5.000.000 dengan syarat tertentu adalah objek bea meterai Rp10.000 `[SRC-1950]` (UU 10/2020 Pasal 3 ayat (2) huruf g, Pasal 5); syarat angka 1 dan 2 serta perlakuannya untuk bukti lunas korporat `[TIDAK DIKETAHUI]` (konsultan pajak, US-1928).
- Kondisi kode `[DOK: backlog.md TD-126, TD-127]` `[DOK: 04-data-dictionary.md A5.4, A20]`:
  - baru verifikasi notifikasi DOKU yang ada; rute notifikasi (TD-126), tabel percobaan pembayaran pasien (A12), dan adaptor Checkout (TD-127) belum dibangun;
  - `partner` belum punya NPWP atau status PKP; `partner_bank_account` baru ada di data dictionary;
  - jalur transfer manual US-1910 (`bank_statement_entry`, `b2b_payment_allocation`) sudah dibangun dan teruji (commit `6a733b6`).

## Keputusan

1. **Aliran dana** `[USER] P1, P4, Q1` `[KEPUTUSAN-1625]`:
   - satu pembayaran per percobaan dibuat lewat DOKU Checkout dengan `additional_info.settlement` satu baris: bagian klinik bertipe `FIX` ke `bank_account_settlement_id` klinik; sisa Net Settlement masuk ke rekening utama Ruang Sehat `[SRC-1946]`;
   - **bagian klinik** = (harga klinik per peserta × jumlah ditagih) + PPN bagian klinik − MDR QRIS terkonfigurasi (hanya bila metodenya QRIS);
   - MDR QRIS terkonfigurasi = tarif QRIS segmen korporat yang berlaku (butir 5) atas total invoice, dibulatkan ke Rupiah penuh setengah ke atas (pola KEPUTUSAN-673);
   - sisa untuk Ruang Sehat = margin + PPN bagian Ruang Sehat + (biaya metode yang dibayar HR − biaya aktual DOKU) untuk metode non-QRIS, atau + (MDR QRIS terkonfigurasi − MDR aktual) untuk QRIS. Selisih tarif terhadap biaya aktual muncul di rekonsiliasi (butir 8);
   - perjanjian klinik wajib memuat potongan MDR QRIS dari bagian klinik `[USER] Q1` (prasyarat production).
2. **Penjaga split, gagal-tertutup** `[KEPUTUSAN-1626]`: instruksi dibentuk server dari harga terkunci, pengaturan pajak terkunci, tarif metode, dan rekening klinik Aktif, lalu disimpan sebagai baris T `b2b_fund_split_instruction_line` sebelum DOKU dipanggil (pola DD A12.7). Pembayaran **tidak dibuat** (tanpa panggilan DOKU) bila:
   - klinik belum punya rekening settlement Aktif (butir 9);
   - bagian klinik melebihi nominal yang dibayar dikurangi biaya maksimum metode menurut tarif berlaku, karena split yang tidak muat tidak dijalankan dan seluruh dana jatuh ke rekening utama `[SRC-1946]`;
   - jumlah rekening tujuan melebihi batas DOKU (8 menurut `[SRC-1946]`, menunggu PT-36);
   - nominal melebihi batas nominal metode (PB-27, `[TIDAK DIKETAHUI]` sampai PT-36).
   Kegagalan penjaga memberi peringatan ke Keuangan; HR menerima pesan umum tanpa sebab internal.
3. **Invoice atas nama klinik, tanpa rekening tujuan** `[USER] P2, P7` `[KEPUTUSAN-1627]`:
   - isi: identitas klinik sebagai penyedia jasa dan penerbit (nama badan, alamat, NPWP bila ada); Ruang Sehat sebagai platform dan penagih lewat payment gateway; data perusahaan (sudah ada); nomor, tanggal terbit, jatuh tempo; baris layanan (harga klinik per peserta × jumlah ditagih); baris "Biaya platform Ruang Sehat" (margin dirinci, pengecualian korporat AB-13); PPN per pihak sesuai pengaturan atau label "Dibebaskan"; total; keterangan "Dokumen ini bukan Faktur Pajak"; rujukan nomor faktur pajak dari klinik setelah diisi (butir 4); **tanpa rekening tujuan**, karena pembayaran hanya lewat menu Tagihan;
   - satu invoice hanya untuk satu klinik (pesanan korporat sudah satu rekanan per pesanan, US-1906);
   - identitas klinik disalin saat terbit ke tabel anak `b2b_invoice_issuer` (T, 1:1 dengan invoice; pola salinan KEPUTUSAN-1323), sehingga struktur `b2b_invoice` yang sudah ada tidak diubah selain kolom rekening yang menjadi opsional untuk kanal baru (keputusan DBA, Paket 4A);
   - unsur faktur pajak Pasal 13 ayat (5) `[SRC-1949]` tidak dipenuhi oleh dokumen ini dan memang tidak dimaksudkan: faktur pajak diterbitkan klinik (dan Ruang Sehat bila PKP) di luar aplikasi `[USER] P8`. Penomoran invoice per klinik atau global, tanda tangan, dan kelayakan satu dokumen yang memuat jasa dua pihak `[TIDAK DIKETAHUI]`, **prasyarat production: persetujuan konsultan pajak (PT-73)**.
4. **Pajak dapat diatur** `[USER] P8` `[KEPUTUSAN-1628]`:
   - data master berlaku-mulai, diatur Keuangan, setiap perubahan mencatat E-14: profil pajak klinik (`partner_tax_profile`: status PKP, NPWP), profil pajak Ruang Sehat (status PKP, NPWP), dan perlakuan PPN per jenis biaya (layanan klinik per jenis layanan yang sudah ada di `service_type.tax_treatment`, biaya platform, biaya layanan pembayaran). Tarif tetap dari `tax_rate` (PB-21);
   - saat konfirmasi pesanan, PPN dihitung **per pihak** (PPN bagian klinik atas harga klinik, PPN bagian Ruang Sehat atas margin) dari pengaturan yang berlaku lalu dikunci bersama harga (AB-81). Kolom `partner_tax_idr` dan `platform_tax_idr` sudah ada (KEPUTUSAN-675/676); perlakuan, status PKP, dan dasar per pihak dikunci di tabel anak 1:1 `corporate_order_tax_lock` (T) supaya baris harga terkunci lama tidak diubah (rekomendasi, keputusan DBA Paket 1B);
   - pengaturan yang belum lengkap (profil pajak klinik, profil Ruang Sehat, perlakuan jenis biaya, atau tarif) menolak ringkasan dan konfirmasi tanpa efek, memakai kode `3122` yang cakupannya diperluas (pola KEPUTUSAN-673 butir 5); tidak pernah dihitung 0% diam-diam;
   - PPN atas biaya layanan pembayaran: perlakuannya `[TIDAK DIKETAHUI]` (PT-73). Sampai dijawab, perlakuan jenis biaya ini wajib diisi Keuangan dan tanpa isian metode non-QRIS tidak ditawarkan;
   - nomor faktur pajak dari klinik dicatat append-only sesudah Lunas di `b2b_invoice_tax_invoice_ref` (T; koreksi lewat baris pembalik), lalu tampil di invoice. Waktu pembuatan faktur mengikuti Pasal 13 ayat (1a) `[SRC-1949]` dan menjadi tanggung jawab klinik. Pemasuk nomor di rilis pertama: tim Keuangan Ruang Sehat di Back Office (sub-peran Keuangan, E-08); input oleh admin klinik lewat portal rekanan menyusul di rilis berikutnya (US-1929, Could) `[USER]` Q4 = A `[KEPUTUSAN-1637]` (PT-80 terjawab).
5. **Biaya layanan pembayaran** `[USER] P4, Q1` `[KEPUTUSAN-1629]`:
   - tarif per metode di `payment_method_fee` (DD A6.4, berlaku-mulai, Keuangan, E-14) dengan kolom segmen `corporate`;
   - metode non-QRIS: biaya dibebankan ke HR (`charged_to = payer`), tampil saat HR memilih metode, dikunci pada percobaan; `invoice_amount_idr + fee_idr = amount_idr` (CHECK); nominal invoice tidak berubah;
   - QRIS: biaya bagi HR selalu Rp0; tarif QRIS segmen korporat wajib `charged_to = partner_share` dan dipakai menghitung potongan bagian klinik (butir 1). Isian QRIS dengan `charged_to = payer` ditolak validasi (`1001`) `[SRC-24]`;
   - pembulatan biaya ke Rupiah penuh setengah ke atas; margin tidak dikenakan atas biaya metode (AB-11a);
   - biaya aktual dari laporan DOKU dicatat terpisah (ADR-015 butir 8); selisihnya muncul di rekonsiliasi;
   - pembebanan biaya metode non-QRIS ke pembayar badan usaha tetap dalam cakupan L-12 (diperluas ke korporat).
6. **Percobaan pembayaran** (pola ADR-015 butir 5, DD A12.1–A12.6, tabel sendiri berawalan `b2b_`) `[KEPUTUSAN-1630]`:
   - tabel: `b2b_payment_attempt` (T), `b2b_payment_attempt_gateway_ref` (T), `b2b_payment_attempt_status_event` / `_state` (R/P), `b2b_payment_receipt` (T, UQ `gateway_transaction_ref`), `b2b_payment_capture` (T, **UQ per invoice**), `b2b_fund_split_instruction_line` (T);
   - percobaan dicatat bersama kunci idempotensinya **sebelum** DOKU dipanggil; kunci dikirim sebagai `Request-Id` `[SRC-1125]`; panggilan DOKU di luar transaksi database (KEPUTUSAN-125);
   - `payment_method_types` berisi **satu** metode terpilih supaya biaya yang dikunci sesuai metode yang dipakai `[SRC-1947]`;
   - referensi ke DOKU (`order.invoice_number`) adalah nomor per percobaan berformat `KP-YYMMDD-XXXXXX` (16 karakter, di bawah batas 30 `[SRC-1124]`), tanpa data pribadi (ADR-013 butir 7). Nomor invoice B2B tidak dipakai langsung karena satu invoice dapat punya beberapa percobaan berurutan;
   - satu invoice paling banyak satu percobaan aktif, ditegakkan di transaksi yang mengunci proyeksi invoice; metode lain baru dapat dipilih setelah instruksi aktif kedaluwarsa atau dinyatakan gagal/dibatalkan oleh DOKU;
   - **masa berlaku instruksi** `[USER] Q2` = nilai terkecil antara batas maksimum DOKU untuk metode itu (`[TIDAK DIKETAHUI]`, PT-36; selama belum diketahui dipakai nilai konfigurasi yang divalidasi di sandbox, TD-125) dan sisa waktu sampai akhir hari jatuh tempo invoice (WIB, KEPUTUSAN-1322), dikirim sebagai `payment_due_date` dalam menit `[SRC-1947]` (PB-26). Invoice yang sudah lewat jatuh tempo tidak dapat dibuatkan instruksi; penyelesaiannya (invoice pengganti dengan jatuh tempo baru oleh Keuangan, US-1909 AC2) mengikuti PT-63;
   - tabel korporat dipisah dari A12 pasien karena rantai FK komposit A12 terikat ke `patient_order`, isolasi tenant perusahaan (ADR-028 butir 1), dan kedua set belum dibangun.
7. **Notifikasi dan pelunasan** `[KEPUTUSAN-1631]`:
   - rute notifikasi tetap **satu**, yaitu rute ADR-033 (HMAC, `Request-Id` unik, badan maks. 64 KiB, jawaban seragam); tidak ada rute publik baru;
   - job pemroses memilah notifikasi menurut referensi DOKU: awalan `KP-` ke tabel `b2b_`, selain itu ke A12 pasien; referensi yang tidak dikenal disimpan sebagai bukti saja;
   - Lunas hanya bila tiga syarat terpenuhi: notifikasi sah, **cek status DOKU** cocok (ADR-033 butir 10, `[SRC-1129]`), dan nominal = `amount_idr` percobaan;
   - dalam satu transaksi beraudit: tangkapan, invoice Terbit → Lunas (pelaku `system`), pesanan "Lunas, menunggu jadwal", jurnal (butir 10), outbox "pesanan terbayar" ke klinik (ADR-014 butir 2), dan email ke HR;
   - penilaian dana mengikuti pola `assess_receipt`: nominal berbeda, dana kedua untuk invoice yang sudah Lunas, atau dana untuk invoice/pesanan Dibatalkan **tidak mengubah status** dan masuk antrean Keuangan (diselesaikan lewat butir 8);
   - isi fungsi `app.fn_b2b_inv_state_payment_guard()` (trigger `tg_b2b_inv_state_payment_guard`) diganti lewat migrasi baru: Lunas hanya bila ada tepat satu tangkapan untuk invoice itu dengan `invoice_amount_idr = total_idr`; pembatalan invoice ditolak selama ada percobaan aktif; Lunas → Terbit tetap ditolak. Syarat lama berbasis alokasi mutasi tetap untuk data lama (jalur US-1910) tanpa jalur penulisan baru (butir 11). Rancangan fisik: `docs/05-physical-schema.md` §16.
8. **Rekonsiliasi harian dan kasus manual** `[USER] P6` `[KEPUTUSAN-1632]`:
   - job harian memanggil cek status untuk percobaan yang belum final, mencocokkan tangkapan dengan jurnal, dan (setelah PT-36 menyebut sumber laporan split) membandingkan laporan split dan biaya dengan instruksi;
   - split yang tidak dijalankan, rekening atau nominal berbeda dari instruksi, dan dana tanpa notifikasi memicu peringatan tinggi ke Keuangan dan Super Admin;
   - kasus khusus (dana ganda, nominal berbeda, dana sesudah batal, split gagal yang mendaratkan bagian klinik di rekening Ruang Sehat, penyelesaian sesudah bayar) diselesaikan di luar aplikasi dan dicatat di `b2b_manual_settlement_note` (T, persetujuan orang kedua, E-08). Catatan ini tidak mengubah status invoice dan tidak memindahkan uang;
   - **penutupan manual pesanan** `[USER] Q5` `[KEPUTUSAN-1638]` (rancangan teknis `[KEPUTUSAN-1639]`, PT-81 terjawab):
     - status pesanan korporat baru "Ditutup manual", kode database `closed_manually`, menambah lima status UP-80 (KEPUTUSAN-1162). Hanya dari status sesudah bayar yang belum selesai: `paid_awaiting_schedule` (Lunas, menunggu jadwal) dan `scheduled` (Terjadwal). Status terminal: tidak ada transisi keluar;
     - alur dua langkah: Keuangan mengajukan penutupan dengan alasan wajib (teks bebas terenkripsi, boleh merujuk catatan penyelesaian), lalu Keuangan lain yang bukan pengaju menyetujui atau menolak. Persetujuan menulis event status `closed_manually` di transaksi yang sama (pelaku penyetuju), E-08 untuk pengajuan dan keputusan, E-09 untuk perubahan status. Satu pengajuan menunggu per pesanan;
     - invoice tetap Lunas; tidak ada refund, pembalik penerimaan, atau jurnal di sistem. Uang yang dikembalikan atau diselesaikan di luar aplikasi dicatat lewat catatan penyelesaian di atas;
     - pesanan "Ditutup manual" tidak dapat dijadwalkan, tidak mengirim undangan peserta baru, dan tampil dengan label itu di web korporat dan Back Office. Klinik pelaksana diberi tahu lewat saluran keluar yang sama dengan penerusan pesanan (US-1917, bentuk payload PT-74); HR aktif perusahaan menerima email tanpa nominal;
     - penegakan database: CHECK status diperluas lewat migrasi; trigger memastikan event `closed_manually` hanya dari dua status itu, pelakunya `rs_admin`, ada keputusan persetujuan yang cocok, dan tidak ada event sesudahnya;
   - refund lewat DOKU baru dibuka lewat CR setelah DOKU mengonfirmasi tertulis perilaku refund atas transaksi ber-split `[SRC-1948]`.
9. **Rekening settlement klinik terverifikasi** (mewujudkan US-205 AC5 dan US-1202 AC3) `[KEPUTUSAN-1633]`:
   - `partner_bank_account`: nomor terenkripsi per wadah (ADR-013, KEPUTUSAN-43), tampil 4 digit; `gateway_recipient_ref` = `bank_account_settlement_id` DOKU (cara pendaftaran: dibuat di DOKU Back Office dan dipakai setelah Verified `[SRC-1946]`);
   - rekening baru Aktif setelah keputusan Verifikator yang **bukan pemasuk data** (`partner_bank_account_decision`, ditegakkan aplikasi dan CHECK database). Verifikator mencocokkan status Verified di DOKU Back Office, 4 digit terakhir, dan nama pemilik; nama pemilik yang berbeda dari nama badan klinik wajib dikonfirmasi dengan alasan;
   - satu rekening Aktif per klinik (UQ parsial sudah dirancang); percobaan yang sudah dibuat memakai snapshot instruksinya, sehingga perubahan rekening tidak mengubah percobaan berjalan;
   - dokumen kepemilikan rekening yang wajib dari klinik `[TIDAK DIKETAHUI]` (PT-82).
10. **Jurnal** (ADR-015 butir 4; bagan akun TD-130) `[KEPUTUSAN-1634]`:
    - tidak ada jurnal saat invoice terbit: invoice atas nama klinik dan piutang bagian klinik bukan milik Ruang Sehat;
    - saat tangkapan: Dr kliring dana korporat di payment gateway (`amount_idr`); Cr bagian rekanan per klinik (bagian klinik `FIX`), pendapatan margin korporat, pemulihan biaya metode (biaya non-QRIS yang dibayar HR atau potongan MDR QRIS dari bagian klinik), dan PPN bagian Ruang Sehat (akun pajak, TD-122);
    - saat laporan split dan biaya: Dr bagian rekanan / biaya payment gateway, Cr kliring dana korporat; sisa kliring berpindah ke kas/bank Ruang Sehat saat settlement;
    - kode tujuan jurnal baru ditambah lewat migrasi CHECK; akun yang belum ada menahan aktivasi production, bukan menunda posting diam-diam. TD-442 (jurnal penerbitan invoice) dan TD-560 (jurnal alokasi mutasi) menjadi usang untuk jalur korporat baru;
    - pola akun wajib dikonfirmasi Keuangan dan konsultan sebelum production.
11. **Transfer manual dan pembatalan** `[USER] P5, P6` `[KEPUTUSAN-1635]`:
    - jalur US-1910 tidak dipasang untuk korporat: rute backoffice mutasi dan alokasi tidak dipasang bila flag `CORPORATE_MANUAL_TRANSFER_ENABLED` mati (bawaan mati di semua lingkungan), layar disembunyikan, test memastikan rute tidak terpasang. Kode, tabel, dan data tetap ada (ADR-004), tanpa penghapusan diam-diam;
    - pembatalan pesanan oleh HR (US-1920) dan invoice pengganti oleh Keuangan (US-1909 AC2) ditolak selama ada percobaan aktif (kode `3152`);
    - tidak ada pembatalan sesudah bayar di sistem; dana yang masuk sesudah pembatalan mengikuti butir 7 dan 8.
12. **Keamanan (T1)**:
    - nominal, biaya, bagian klinik, dan split hanya dihitung server; isian klien yang tidak dikenal (nominal, biaya, rekening) ditolak;
    - `CorporateScope` dan harness isolasi (ADR-028 butir 1) berlaku untuk endpoint pilih metode, bayar, dan status percobaan;
    - URL Checkout bertipe `Sensitive`, tidak masuk log, dan hanya dikembalikan ke HR perusahaan pemilik;
    - Client-Id dan Secret Key DOKU di OpenBao, terpisah untuk sandbox dan production (ADR-025, TD-129);
    - akses DOKU Back Office (yang dapat mengubah split dan rekening settlement) memakai MFA, hak minimum, dan daftar pemegang tertulis; perubahan di Back Office tidak tercatat di audit Ruang Sehat, sehingga dikendalikan lewat rekonsiliasi split (butir 8);
    - data HR yang dikirim ke DOKU dibatasi pada yang diwajibkan (AB-75); bila ada, pengirimannya dicatat E-17;
    - audit: E-08 untuk percobaan, penerimaan, Lunas, dan catatan manual; E-10 untuk rekening settlement; E-14 untuk tarif, profil pajak, dan perlakuan PPN;
    - test negatif wajib (US-1921–US-1927).

## Prasyarat production (butir bergantung pihak luar)

Penagihan korporat lewat payment gateway tidak diaktifkan di production sebelum semua butir di bawah terpenuhi (gerbang G-25, `docs/07-phase-plan.md`):

| Prasyarat | Butir terdampak | Pemilik |
| --- | --- | --- |
| PT-36: konfirmasi tertulis DOKU: status Aggregator Merchant, rekening tujuan split milik badan lain (klinik), dukungan split untuk VA/QRIS/kartu di Checkout, batas 8 atau 10 rekening, biaya per metode, batas nominal per metode, masa berlaku maksimum instruksi per metode, sumber laporan split, perilaku refund dan split gagal | 1, 2, 5, 6, 8, 9 | User + DOKU |
| Konsultan pajak (PT-73, PT-28): format invoice atas nama klinik, penomoran, tanda tangan, PPN per pihak termasuk atas margin dan biaya metode, status jasa pelayanan kesehatan medis, bea meterai bukti lunas | 3, 4, 10 | CEO + konsultan |
| Perjanjian klinik **ditandatangani** per klinik yang ditagihkan lewat jalur ini `[USER] Q6 = B` (PT-82): kuasa penerbitan invoice atas nama klinik, harga klinik terlihat oleh perusahaan, potongan MDR QRIS dari bagian klinik (Q1), rekening settlement dan dokumen kepemilikan, kasus manual sesudah bayar dan penutupan manual (P6, Q5), data dan kerahasiaan. Bahan legal: `docs/cr057-butir-perjanjian-klinik.md` | 1, 3, 8, 9 | User + legal |
| Legal L-12 (diperluas ke korporat) dan L-21 (sisa: kuasa penerbitan invoice dan kedudukan Ruang Sehat sebagai penagih) | 3, 5 | Legal |
| Uji sandbox DOKU (TD-125), bagan akun (TD-130, TD-122), pentest jalur bayar | 6, 7, 10, 12 | Tim |

## Alternatif yang ditolak

- **Tetap transfer manual (ADR-029 apa adanya)**: dibalik pemilik `[USER] P5`; pilihannya antara PT. Arunika menampung bagian klinik (BR-041, `[SRC-20]`) atau dua tagihan.
- **PG ke rekening Ruang Sehat lalu diteruskan ke klinik**: menampung dana rekanan (BR-041), dengan risiko izin BI (L-21) `[SRC-20]`.
- **Seluruh dana ke klinik, komisi ditagih bulanan**: ditolak pemilik `[USER] P1`; Ruang Sehat menanggung risiko komisi tak tertagih.
- **Dua tagihan (klinik dan Ruang Sehat)**: ditolak pemilik `[USER] P2`; HR harus membayar dua kali.
- **MDR QRIS ditanggung Ruang Sehat** (rekomendasi awal Q1): ditolak pemilik `[USER] Q1 = B`.
- **Sub Account DOKU**: menambah saldo yang ditahan, sementara KYC dan refund-nya `[TIDAK DIKETAHUI]` `[SRC-1951]`.
- **Payment Link dari Back Office**: pembuatan lewat API tidak disebut `[SRC-1952]`, sehingga tanpa idempotensi dan split terprogram.
- **Satu set tabel pembayaran untuk pasien dan korporat (polimorfik)**: merusak rantai FK komposit A12, mencampur tenant, dan bergantung pada `patient_order` yang belum ada.
- **Rute notifikasi khusus korporat**: menambah endpoint publik yang butuh amandemen ADR-012, padahal satu rute ADR-033 cukup.
- **Jalur manual sebagai cadangan**: satu invoice dapat lunas dua kali (lewat mutasi dan lewat PG), dan ditolak `[USER] P5`.
- **Refund otomatis lewat PG sekarang**: refund ber-split memotong batch klinik `[SRC-1948]`, perilaku saat saldo kurang `[TIDAK DIKETAHUI]`, dan ditolak `[USER] P6`.
- **Instruksi berlaku tetap 14 hari**: batas maksimum DOKU `[TIDAK DIKETAHUI]`; diganti aturan Q2 = A (selama diizinkan DOKU, tidak melewati jatuh tempo).
- **Nomor invoice B2B sebagai `order.invoice_number` DOKU**: satu invoice dapat punya beberapa percobaan berurutan (ganti metode), sehingga perlu referensi per percobaan.

## Konsekuensi

- Positif: Ruang Sehat tidak menampung bagian klinik di jalur normal; invoice tanpa rekening tujuan menghilangkan dasar invoice palsu berekening lain (B2B-03) karena pembayaran hanya di menu Tagihan; Lunas otomatis tanpa pencatatan mutasi oleh Keuangan; HR melihat rincian yang sama di ringkasan dan invoice.
- Negatif: penagihan korporat bergantung pada PT-36, perjanjian klinik, dan konsultan pajak; harga klinik terlihat oleh perusahaan karena margin dirinci (AB-13 pengecualian korporat); klinik menanggung MDR QRIS (perjanjian); split yang gagal tetap dapat mendaratkan dana klinik di rekening Ruang Sehat (PGK-03), sehingga perlu rekonsiliasi dan catatan manual; invoice yang lewat jatuh tempo harus diganti Keuangan sebelum dapat dibayar.
- Tabel US-1910 tetap ada tetapi tidak menerima data baru untuk korporat; data lama tetap dapat dibaca dan diaudit.
- Status pesanan korporat bertambah satu (`closed_manually`, "Ditutup manual"); tabel transisi kode (`corporate/order/domain.rs`) dan CHECK database diperbarui bersama di Paket 5B (US-1925 AC5–AC9).
- Story baru US-1921–US-1928 (EP-19), ditambah US-1929 (Could, rilis berikutnya: input nomor faktur pajak oleh admin klinik di portal rekanan); US-1905, US-1906, US-1909, US-1910, US-1911, US-1920 diubah (PRD v1.5 draf).
- ADR-029 diberi status "sebagian digantikan ADR-036"; ADR-015, ADR-033, ADR-028, ADR-014 diberi catatan.
