# CR-051: Menu Peserta dan grup peserta, wizard pesanan korporat

Tanggal: 2026-12-07
Versi: 0.2 (siap review; jawaban Q51-1, Q51-2, Q51-3, arah desain, dan keputusan terkait Q-B1 2026-12-07 dimasukkan)
Penyusun: Claude, persona Product Manager + Business Analyst (Tahap 8 change request), dengan tinjauan Tech Lead untuk kelayakan dan urutan teknis
Status: **Disetujui user 2026-12-07 (Telegram)** untuk arah dan keputusan U-1 sampai U-13 (§1). Rancangan rinci di dokumen ini menunggu review. Pertanyaan bisnis yang tersisa (Q51-4) ada di §8.
Tingkat ketelitian: T1 untuk bagian isolasi tenant, data pribadi peserta, dan harga pesanan (`CLAUDE.md` modul kritis Tahap 8: isolasi data per perusahaan, impor data peserta); T2 untuk bagian dokumen perencanaan.

**Label sumber.** `[USER]` adalah pernyataan user yang dikutip apa adanya. `[DOK: berkas]` merujuk dokumen atau kode proyek. `[KEPUTUSAN-xx]` tercatat di `docs/decision-log.md`. `[TIDAK DIKETAHUI]` masuk §8. Angka jam-task adalah **estimasi** dengan metode `[KEPUTUSAN-178]` dan `[KEPUTUSAN-531]`, bukan janji.

**Sumber kebenaran AC.** Teks acceptance criteria yang berlaku ada di `docs/03-prd.md` `[KEPUTUSAN-03]`. Salinan di §4–§5 adalah rekaman usulan CR-051 per 2026-12-07; bila berbeda, PRD yang berlaku.

---

## 0. Ringkasan

- **Permintaan user:** menu Peserta lengkap (daftar, tambah, ubah), grup peserta, dan grup dipilih saat membuat pesanan `[USER]` (U-1). Pembuatan pesanan memakai wizard `[USER]` (U-8).
- **Story baru:** US-1918 "Kelola peserta perusahaan", US-1919 "Kelola grup peserta", dan US-1920 "Batalkan pesanan sebelum dibayar" (Must, Fase 1, CR-051). US-1920 berasal dari jawaban Q51-1 `[USER]` (U-10).
- **Story yang berubah:**
  - US-1906: wizard empat langkah (Paket, Lokasi, Peserta, Ringkasan); peserta dipilih dari grup; jumlah peserta dihitung server dari gabungan anggota grup; daftar peserta dibekukan saat konfirmasi;
  - US-1907: unggahan masuk ke daftar peserta perusahaan (opsional ke satu grup), bukan ke pesanan;
  - US-1908: undangan dikirim ke daftar peserta beku pesanan (catatan saja, tanpa rancang ulang).
- **Dampak teknis utama:** tiga tabel baru (grup, keanggotaan, snapshot grup pesanan), satu tabel rancangan diaktifkan (`corporate_participant`), satu tabel rancangan berubah kelas (`corporate_order_participant` menjadi snapshot), endpoint baru di `/v1/corporate/*`, isian `participant_count` diganti `participant_group_ids` di ringkasan dan konfirmasi pesanan.
- **Koreksi fakta (§2):** pembatalan pesanan + pesanan pengganti **belum ada** di kode. Paket 5a hanya membangun pembatalan invoice + invoice pengganti oleh Keuangan. User menjawab Q51-1 = A, jadi pembatalan oleh HR selama "Menunggu pembayaran" dibangun di US-1920.
- **Desain:** arah visual mockup web korporat disetujui user, ditambah watermark siluet logo Ruang Sehat di pojok kanan bawah setiap halaman (U-12, §6.3).
- **Estimasi tambahan:** ±77 jam-task backend/web (±25%), dalam enam paket kerja (§9–§10).
- **Pertanyaan bisnis untuk user:** satu butir masih terbuka, Q51-4 (§8). Q51-1, Q51-2, dan Q51-3 sudah dijawab.
- **Keputusan terkait di luar lingkup:** Beranda dasbor perusahaan Aktif (Q-B1 A), membalik KEPUTUSAN-431 dan KEPUTUSAN-440 (§6.8).

---

## 1. Latar belakang dan keputusan user

Sampai CR-047 Paket 5b, HR mengetik jumlah peserta saat memesan `[DOK: apps/rs-backend/src/modules/corporate/order/dto.rs]` `CorporateOrderQuoteRequest.participant_count`. Data peserta rencananya diunggah per pesanan setelah konfirmasi (US-1907 AC1 "Given HR membuka pesanan miliknya") `[DOK: 03-prd.md]`. Menu Peserta di web korporat masih bertanda "segera hadir" `[DOK: web/korporat/src/komponen/komponen.test.tsx]`. Data dictionary A20 sudah merancang `corporate_participant` sebagai Master per perusahaan (bukan per pesanan) dan `corporate_order_participant` sebagai keikutsertaan per pesanan, tetapi keduanya belum dimigrasi `[DOK: 04-data-dictionary.md]` A20.

| # | Keputusan | Kutipan / isi | Sumber |
| --- | --- | --- | --- |
| U-1 | Lingkup CR | "lanjtkan full story untuk menu peserta, baik tambah,edit atau daftar peserta. saya mau ada semacam group dalam peserta dan group ini yg dipilih saat membuat pesanan." | `[USER]` Telegram 2026-12-06 23:34 UTC |
| U-2 | Urutan | CR-051 dikerjakan sesudah US-1909 dan sebelum US-1910. Diumumkan orkestrator ke user; user tidak keberatan. Ini bukan kutipan user | Orkestrator, Telegram 2026-12-06 (`[KEPUTUSAN-1411]`) |
| U-3 | Q1 = A | Seorang peserta boleh menjadi anggota lebih dari satu grup | `[USER]` Telegram 2026-12-06 23:36 UTC "A" |
| U-4 | Q2 = A | (a) satu pesanan boleh memilih satu grup atau lebih; (b) peserta pesanan = gabungan anggota grup terpilih, orang yang ada di dua grup dihitung sekali; (c) jumlah peserta dihitung otomatis, tidak diketik; (d) jumlah divalidasi server terhadap minimal/maksimal paket (KEPUTUSAN-576) | `[USER]` Telegram 2026-12-07 00:04 UTC "A" |
| U-5 | Pratinjau | "saat pilih group, harus ada preview list pesertanya agat tidak salah." Pratinjau daftar gabungan (nama, kontak tersamar sebagian, grup asal) dengan total yang ditandai bila di luar minimal/maksimal, sebelum pindah ke ringkasan | `[USER]` Telegram 2026-12-07 00:05 UTC |
| U-6 | Q3 = A | Daftar peserta pesanan dibekukan (snapshot) saat konfirmasi. Perubahan grup atau peserta sesudahnya tidak mengubah pesanan terkonfirmasi maupun invoice-nya | `[USER]` Telegram 2026-12-07 00:05 UTC "A" |
| U-7 | Q4 = B | Tidak ada penggantian peserta setelah konfirmasi di rilis ini. Perubahan apa pun lewat batal + pesanan pengganti. Ini menjawab bagian "penggantian peserta" PT-63. Perubahan jumlah peserta setelah invoice juga lewat batal + pengganti | `[USER]` Telegram 2026-12-07 00:06 UTC "B" (lihat koreksi §2 K-1) |
| U-8 | Wizard | "pembuatan pesanan dibuat menggunakan metode wizard agar lebih nyaman untuk HR" | `[USER]` Telegram 2026-12-07 00:06 UTC |
| U-8a | Langkah wizard | 1 Paket, 2 Lokasi, 3 Peserta (grup + pratinjau), 4 Ringkasan dan konfirmasi; Kembali/Lanjut di setiap langkah, penanda langkah, isian tetap saat kembali. Tombol "Buat pesanan" membuka wizard; tombol pesan di katalog membuka wizard di langkah 2 dengan paket terpilih. Diusulkan orkestrator dan diumumkan ke user; user tidak keberatan. Ini bukan kutipan user | Orkestrator, Telegram 2026-12-07 (`[KEPUTUSAN-1417]`) |
| U-9 | Q5 = A | Isian opsional "Nomor induk karyawan" pada peserta, juga sebagai kolom impor CSV/XLSX | `[USER]` Telegram 2026-12-07 00:07 UTC "A" |
| U-10 | Q51-1 = A | HR membatalkan sendiri pesanan terkonfirmasi selama masih "Menunggu pembayaran"; invoice ikut dibatalkan otomatis; HR membuat pesanan pengganti lewat wizard. Tidak ada pembatalan setelah pembayaran di rilis ini (refund) | `[USER]` Telegram 2026-12-07 00:52 UTC "A" |
| U-11 | Q51-2 = A | Unggahan berisi orang yang sudah terdaftar (email, nomor HP, atau nomor induk karyawan sama) tidak membuat duplikat; bila grup tujuan dipilih, orang itu dimasukkan ke grup; data lama tidak ditimpa | `[USER]` Telegram 2026-12-07 00:53 UTC "A" |
| U-13 | Q51-3 = B | Langkah Peserta di wizard punya pilihan bawaan "Semua peserta": semua peserta aktif perusahaan, tanpa duplikat, dengan pratinjau dan pemeriksaan minimal/maksimal yang sama | `[USER]` Telegram 2026-12-07 01:28 UTC "Q51-3 B" |
| U-12 | Desain | Arah visual mockup di folder desain korporat disetujui: "selebihnya desain ini oke, lanjutkan". Tambahan: "silhouette besar logo ruang sehat ditiap page... pojok kanan bawah, jadi seperti watermark" (kutipan sebagian seperti diteruskan orkestrator) | `[USER]` Telegram 2026-12-07 01:27 UTC |

Persetujuan CR: user menyetujui arah dan keputusan di atas lewat Telegram 2026-12-07 (instruksi orkestrator). Keputusan U-1 sampai U-9 tercatat sebagai `[KEPUTUSAN-1410]` sampai `[KEPUTUSAN-1418]`; U-10 sampai U-12 sebagai `[KEPUTUSAN-1430]` sampai `[KEPUTUSAN-1432]`; U-13 sebagai `[KEPUTUSAN-1438]`. Keputusan terkait di luar lingkup CR-051 (Beranda dasbor, Q-B1): `[KEPUTUSAN-1439]`, lihat §6.8.

---

## 2. Koreksi fakta dan ketegangan dengan dokumen yang berlaku

| # | Temuan | Dasar | Perlakuan |
| --- | --- | --- | --- |
| K-1 | Pertanyaan Q4 menyebut "batal + pesanan pengganti, yang sudah ada (Paket 5a)". Yang dibangun Paket 5a adalah **pembatalan invoice + invoice pengganti oleh Keuangan** (`POST /backoffice/v1/corporate-invoices/{id}/replacement`), dengan pesanan dan jumlah peserta yang sama. **Pembatalan pesanan belum ada**: transisi ke Dibatalkan menunggu PT-63 (TD-350) | `[DOK: apps/rs-backend/src/modules/corporate/order/domain.rs]` komentar "→ Selesai, Dibatalkan: belum ada transisinya (PT-63, TD-350)"; `[DOK: backlog.md]` US-1909 Paket 5a; `[DOK: 05-response-codes.md]` `3124`, `3125` | Keputusan U-7 tetap dicatat apa adanya. Diajukan sebagai Q51-1 dan **dijawab A** (U-10): pembatalan pesanan oleh HR selama "Menunggu pembayaran" dibangun di US-1920 (§4.3), dengan memakai ulang pola pembatalan invoice Paket 5a. Sampai US-1920 selesai, peserta dan jumlah peserta tidak dapat diubah setelah konfirmasi |
| K-2 | ADR-028 butir 5: "NIK hanya diterima bila paket menandai `requires_nik` (PT-66)". Setelah CR-051, data peserta tidak lagi terikat pada satu paket, sehingga syarat itu tidak dapat diperiksa saat peserta ditambah atau diimpor. Penanda `requires_nik` juga belum ada di kode | `[DOK: adr/ADR-028-tenant-perusahaan-dan-data-peserta.md]` butir 5; pencarian `requires_nik` di `apps/rs-backend/src` tanpa hasil (2026-12-07); `[DOK: crates/participant-import/src/lib.rs]` `NikPolicy::Discard` | Tidak mengubah ADR yang sudah diterima. Isian NIK **dinonaktifkan** di menu Peserta dan impor sampai PT-66 menetapkan paket yang mewajibkan NIK `[KEPUTUSAN-1428]`. Aturan pengaktifannya nanti menyentuh ADR-028 butir 5, jadi diputuskan user saat PT-66 dijawab (§8 catatan) |
| K-3 | Data dictionary A20 merancang `corporate_order_participant` sebagai kelas T ("pencabutan lewat baris pembalik"). Keputusan U-6/U-7 (beku, tanpa penggantian) dan pola ADR-013 butir 5 ("snapshot data pribadi di tabel snapshot kelas Master yang ikut dianonimkan") lebih cocok dengan kelas MS | `[DOK: 04-data-dictionary.md]` A20; `[DOK: adr/ADR-013-perlindungan-data-pribadi-spesifik.md]` butir 5; `[DOK: 05-physical-schema.md]` §4.4 | Kelas diubah ke MS `[KEPUTUSAN-1419]`; DD A20 diperbarui di task migrasi (P4) dengan review DBA |
| K-4 | PRD menulis aturan validasi profil di US-105 **AC1a** (bukan AC1) | `[DOK: 03-prd.md]` US-105 | Rujukan memakai US-105 AC1a |
| K-5 | Tombol "Unggah peserta" di layar KR-24 dan panel "Langkah berikutnya" KR-26 mengandaikan unggah per pesanan setelah konfirmasi | `[DOK: design/brief-web-korporat.md]` KR-24, KR-26, KR-30–KR-36; `[KEPUTUSAN-1374]` | Brief desain diperbarui di P2 dan P4 (§6.3). Layout KR-30–KR-32 dipakai ulang apa adanya di menu Peserta |

---

## 3. Scope

**Masuk:**
- Menu Peserta di `web/korporat`: daftar dengan pencarian, filter grup, dan halaman; tambah; ubah; hapus lunak (US-1918).
- Grup peserta: buat, ganti nama, hapus, tambah/keluarkan anggota (US-1919).
- Isian opsional nomor induk karyawan di formulir dan kolom impor (U-9).
- Wizard pesanan empat langkah dengan pratinjau peserta dan jumlah peserta otomatis, termasuk pilihan bawaan "Semua peserta" (US-1906, U-13).
- Snapshot peserta dan grup pesanan saat konfirmasi (US-1906 AC2).
- Pembatalan pesanan oleh HR selama "Menunggu pembayaran", invoice ikut dibatalkan, lalu pesanan pengganti lewat wizard (US-1920, U-10).
- Pengalihan unggahan US-1907 ke daftar peserta perusahaan, opsional ke satu grup; orang yang sudah terdaftar dimasukkan ke grup tanpa duplikat dan tanpa menimpa data (U-11).
- Tampilan halaman web korporat yang dibangun atau diubah CR-051 mengikuti arah visual mockup yang disetujui user, dan watermark siluet logo dipasang di kerangka semua halaman terautentikasi `web/korporat` (U-12, §6.3).
- Pembaruan dokumen terkait: PRD, backlog, decision log, traceability (paket ini); DD A20, brief desain, registry kode respons, OpenAPI (di paket kerja masing-masing).

**Tidak masuk:**
- Penggantian peserta atau perubahan jumlah setelah konfirmasi (U-7); jalurnya pembatalan + pengganti (US-1920).
- Pembatalan setelah pembayaran (status Lunas–menunggu jadwal dan sesudahnya) dan refund pesanan korporat (U-10); tetap PT-63.
- Beranda dasbor perusahaan Aktif (keputusan Q-B1, `[KEPUTUSAN-1439]`): keputusan terpisah dari CR-051, dicatat di §6.8 sebagai pekerjaan terkait.
- Rancang ulang undangan US-1908 (hanya catatan sumber data, §5.3).
- Aktivasi NIK peserta (menunggu PT-66, K-2).
- Ekspor daftar peserta ke CSV (tidak diminta; bila kelak dibuat, berlaku penetralan US-1907 AC6 dan TD-142).
- Pemulihan peserta atau grup yang sudah dihapus lewat UI `[KEPUTUSAN-1426]`.
- Grup "Semua peserta" yang tersimpan sebagai grup: tidak dibuat. "Semua peserta" hanya pilihan bawaan di wizard (U-13, `[KEPUTUSAN-1438]`).

---

## 4. Story baru

### 4.1 US-1918 Kelola peserta perusahaan (T1, data karyawan)

Sebagai HR perusahaan aktif, saya ingin mengelola daftar peserta perusahaan saya (melihat, menambah, mengubah, menghapus), agar data karyawan cukup diisi sekali dan dipakai berulang untuk pesanan.
Rujukan: BR-139, BR-145, AB-86, ADR-003, ADR-013 butir 4, ADR-028 butir 1, 2, 4, 5, CR-051 `[USER]` · Audit: E-18, E-16, E-05

- AC1. Given perusahaan Aktif, When HR membuka menu Peserta, Then tampil peserta perusahaannya yang belum dihapus, urut nama, 20 per halaman (paling banyak 100) dengan halaman berikutnya, berisi nama, kontak tersamar, nomor induk karyawan bila ada, dan nama grupnya. Bila kosong, tampil "Belum ada peserta" dengan tombol "Tambah peserta" dan "Impor berkas" `[KEPUTUSAN-1422]` `[KEPUTUSAN-1424]`.
- AC2. Given daftar peserta, When HR mencari teks (nama, email, nomor HP, atau nomor induk karyawan) dan/atau memfilter satu grup atau "Tanpa grup", Then hanya peserta perusahaannya yang cocok yang tampil. NIK tidak dapat dicari `[KEPUTUSAN-1422]`.
- AC3. Given HR mengisi nama, email dan/atau nomor HP, tanggal lahir, nomor induk karyawan (opsional), dan grup (opsional, boleh lebih dari satu `[USER]` U-3), When menyimpan, Then peserta tersimpan di perusahaan dari sesi (AB-86), menjadi anggota grup terpilih, dan E-18 tercatat tanpa isi data `[KEPUTUSAN-1421]`.
- AC4. (negatif, validasi) Given nama melanggar aturan nama US-105 AC1a setelah pemangkasan tepi US-1907 AC6 (KEPUTUSAN-774, KEPUTUSAN-775); email atau nomor HP tidak valid (aturan US-1907 AC4, nomor HP US-105 AC1a); email dan nomor HP sama-sama kosong; tanggal lahir tidak sah, di masa depan, atau lebih dari 120 tahun lalu (US-105 AC1a); atau nomor induk karyawan melanggar `[KEPUTUSAN-1429]`, When menyimpan, Then ditolak per field (KU-01), isian yang benar tidak hilang, dan pesan tidak menggemakan isi. Perlakuan usia anak `[TIDAK DIKETAHUI]` (PT-77), sama dengan US-1907 AC13.
- AC5. (negatif, ganda) Given email, nomor HP, nomor induk karyawan, atau NIK (blind index) sama dengan peserta lain yang belum dihapus di perusahaan yang sama, When menambah atau mengubah, Then ditolak per field (409) tanpa menyebut nama atau data peserta lain. Data yang sama di perusahaan lain tidak dianggap ganda `[KEPUTUSAN-1420]`.
- AC6. Given belum ada paket yang mewajibkan NIK (PT-66), When HR menambah atau mengubah peserta, Then isian NIK tidak tersedia dan NIK yang dikirim ditolak. Setelah PT-66 diputuskan, NIK disimpan terenkripsi, blind index, dan 4 digit terakhir (ADR-013 butir 4, ADR-028 butir 4), dan HR hanya melihat 4 digit terakhir `[KEPUTUSAN-1428]`.
- AC7. Given HR membuka detail peserta, When data tampil, Then E-05 tercatat sebelum data dikirim (ADR-028 butir 1), respons tidak disimpan di cache (`no-store`), dan tidak ada data akun pasien peserta (US-1908 AC8).
- AC8. Given HR mengubah data peserta, When tersimpan, Then E-18 mencatat nama field yang berubah tanpa nilainya, dan pesanan terkonfirmasi beserta invoice-nya tidak berubah (snapshot US-1906 AC2, `[USER]` U-6).
- AC9. (negatif, konflik) Given dua HR mengubah peserta yang sama, When perubahan kedua disimpan berdasarkan versi lama, Then ditolak (409) dan HR diminta memuat ulang `[KEPUTUSAN-1426]`.
- AC10. Given HR menghapus peserta, When mengonfirmasi lewat dialog yang menyebut jumlah pesanan aktif yang memuat peserta itu dan bahwa pesanan itu tidak berubah, Then peserta dihapus lunak dengan alasan (ADR-003), keluar dari semua grup, tidak tampil dan tidak dapat dipilih lagi (KU-04), snapshot di pesanan terkonfirmasi tetap utuh, dan E-16 tercatat `[KEPUTUSAN-1426]`.
- AC11. (negatif, isolasi) Given HR perusahaan A, When membuka, mengubah, atau menghapus peserta perusahaan B dengan ID-nya, atau memfilter dengan grup perusahaan B, Then dijawab 404 tanpa membocorkan keberadaan data, dan percobaan tercatat gagal (KU-03, US-1904 AC3).
- AC12. (negatif) Given perusahaan Menunggu verifikasi, Ditolak, atau Nonaktif, When HR memanggil endpoint peserta, Then ditolak seperti US-1905 AC4.
- AC13. (negatif) Given permintaan tambah peserta yang sama terkirim dua kali, When diterima server, Then hanya satu peserta yang dibuat (KU-05).

Data peserta nyata tetap menunggu L-17 dan gerbang G-26; pembangunan memakai data sintetis `[DOK: adr/ADR-028-tenant-perusahaan-dan-data-peserta.md]` Konsekuensi.

### 4.2 US-1919 Kelola grup peserta (T1, data karyawan)

Sebagai HR perusahaan aktif, saya ingin mengelompokkan peserta ke dalam grup (misalnya per divisi atau lokasi kerja), agar saat memesan cukup memilih grup.
Rujukan: BR-139, BR-145, AB-86, ADR-003, CR-051 `[USER]` · Audit: E-18, E-16

- AC1. Given perusahaan Aktif, When HR membuka daftar grup, Then tampil grup perusahaannya yang belum dihapus dengan nama dan jumlah anggota aktif. Bila kosong, tampil "Belum ada grup" dengan tombol "Buat grup".
- AC2. Given HR mengisi nama grup, When menyimpan, Then grup dibuat di perusahaan dari sesi dan E-18 tercatat.
- AC3. (negatif) Given nama grup kosong, lebih dari 100 karakter setelah dipangkas, atau sama (tanpa membedakan huruf besar-kecil) dengan grup lain yang belum dihapus di perusahaannya, When menyimpan, Then ditolak per field (KU-01) `[KEPUTUSAN-1424]`.
- AC4. Given HR mengganti nama grup, When tersimpan, Then nama baru tampil, pesanan terkonfirmasi tetap menampilkan nama grup saat konfirmasi, dan E-18 tercatat.
- AC5. Given HR menambahkan satu atau beberapa peserta ke grup (paling banyak 500 per kiriman), When tersimpan, Then mereka menjadi anggota; peserta yang sudah menjadi anggota tidak digandakan; peserta boleh menjadi anggota lebih dari satu grup `[USER]` U-3; E-18 mencatat jumlah tanpa data peserta.
- AC6. Given HR mengeluarkan peserta dari grup, When tersimpan, Then keanggotaannya berakhir, peserta tetap ada di daftar peserta dan di grup lain, pesanan terkonfirmasi tidak berubah, dan E-18 tercatat.
- AC7. Given HR menghapus grup, When mengonfirmasi dengan alasan, Then grup dan keanggotaannya dihapus lunak (ADR-003), pesertanya tidak terhapus, grup tidak dapat dipilih di pesanan baru (KU-04), pesanan terkonfirmasi tidak berubah, dan E-16 tercatat `[KEPUTUSAN-1426]`.
- AC8. Given HR membuka detail grup, When anggota tampil, Then tampilan, halaman, dan pencarian mengikuti US-1918 AC1–AC2.
- AC9. (negatif, isolasi) Given HR perusahaan A, When membuka, mengubah, atau menghapus grup perusahaan B, atau menambahkan peserta perusahaan B ke grupnya (atau peserta sendiri ke grup perusahaan B), Then seluruh permintaan dijawab 404 tanpa perubahan apa pun dan tercatat gagal (KU-03).
- AC10. (negatif) Given peserta atau grup sudah dihapus, When dipakai di permintaan grup, Then dijawab 404 tanpa perubahan (KU-04).
- AC11. (negatif) Given perusahaan Menunggu verifikasi, Ditolak, atau Nonaktif, When HR memanggil endpoint grup, Then ditolak seperti US-1905 AC4.

### 4.3 US-1920 Batalkan pesanan sebelum dibayar (T1, penagihan)

Sebagai HR, saya ingin membatalkan sendiri pesanan yang belum dibayar lalu membuat pesanan pengganti, agar kesalahan paket, lokasi, atau peserta dapat dibetulkan tanpa menghubungi Layanan Pelanggan.
Rujukan: BR-135, BR-141, BR-142, AB-81, ADR-004, ADR-029 (Diusulkan), US-1906 AC6, US-1909 AC2, CR-051 `[USER]` Q51-1 = A (KEPUTUSAN-1430) · Audit: E-09, E-08

Dasar teknis yang dipakai ulang: pembatalan invoice Paket 5a di `apps/rs-backend/src/modules/corporate/billing/replace.rs` berjalan dalam satu `audit::in_audited_tx`. Langkahnya: proyeksi invoice dikunci `FOR UPDATE`; hanya Terbit atau Lewat jatuh tempo yang boleh dibatalkan (selain itu `409` `3005`); perusahaan terhapus ditolak `3125`; transisi Dibatalkan lewat `status_flow` di savepoint dengan kode alasan; event E-08 bertenant perusahaan; baris invoice tidak pernah diubah (ADR-004) `[DOK: apps/rs-backend/src/modules/corporate/billing/replace.rs]`. Yang berbeda: (1) tabel pelaku invoice sekarang hanya mengizinkan admin Ruang Sehat membatalkan (`actor_may`, KEPUTUSAN-1325) `[DOK: apps/rs-backend/src/modules/corporate/billing/domain.rs]`, jadi HR ditambahkan **hanya** untuk pembatalan yang menyertai pembatalan pesanan; (2) tanpa invoice pengganti; (3) transisi pesanan Menunggu pembayaran → Dibatalkan oleh HR, yang sekarang belum ada (TD-350) `[KEPUTUSAN-1434]`.

- AC1. Given pesanan perusahaannya berstatus "Menunggu pembayaran" dan invoice berlakunya belum punya alokasi pembayaran, When HR menekan "Batalkan pesanan" lalu mengonfirmasi di dialog (dialog menyebut bahwa invoice ikut dibatalkan dan pesanan tidak dapat dikembalikan), Then dalam satu transaksi pesanan berstatus "Dibatalkan" dengan pelaku HR, invoice berlakunya berstatus "Dibatalkan" dengan kode alasan pembatalan pesanan tanpa invoice pengganti, snapshot peserta tetap utuh, dan E-09 (status pesanan) serta E-08 (pembatalan invoice) tercatat bertenant perusahaan `[USER]` U-10.
- AC2. Given pesanan dibatalkan, When HR menekan "Buat pesanan pengganti", Then wizard terbuka dengan paket, lokasi, dan pilihan grup dari pesanan lama sudah terisi dan dapat diubah; harga dihitung ulang dan pesanan pengganti adalah pesanan baru dengan invoice baru (US-1906) `[KEPUTUSAN-1435]`.
- AC3. (negatif, status) Given pesanan berstatus selain "Menunggu pembayaran" (Lunas–menunggu jadwal, Terjadwal, Selesai), When HR membatalkan, Then ditolak `409` `3005` tanpa efek, dan layar mengarahkan ke Layanan Pelanggan. Pembatalan setelah pembayaran dan refund tidak ada di rilis ini `[USER]` U-10 (PT-63).
- AC4. (negatif, sudah ada pembayaran) Given invoice pesanan sudah punya alokasi pembayaran (termasuk sebagian, US-1910 AC3) walaupun pesanan masih "Menunggu pembayaran", When HR membatalkan, Then ditolak tanpa efek, karena uang yang sudah diterima butuh refund `[KEPUTUSAN-1434]`.
- AC5. (negatif, kiriman ganda) Given permintaan batal terkirim dua kali, atau dikirim ulang setelah berhasil, When diterima server, Then hanya satu pembatalan pesanan dan satu pembatalan invoice yang terjadi; permintaan kedua dijawab dengan pesanan yang sama tanpa event audit baru (KU-05).
- AC6. (negatif, rebutan) Given HR membatalkan bersamaan dengan Keuangan mencatat pelunasan atau membatalkan invoice dan menerbitkan pengganti, When keduanya diproses, Then hanya yang terkunci lebih dulu yang berhasil; yang lain ditolak `409` `3005` tanpa efek. Bila Keuangan sudah menerbitkan invoice pengganti, pembatalan pesanan membatalkan invoice pengganti yang berlaku itu.
- AC7. (negatif, isolasi) Given HR perusahaan A, When membatalkan pesanan perusahaan B dengan ID-nya, Then dijawab 404 tanpa efek dan percobaan tercatat gagal (KU-03, US-1904 AC3).
- AC8. (negatif) Given perusahaan Menunggu verifikasi, Ditolak, Nonaktif, atau sudah dihapus, When HR membatalkan, Then ditolak tanpa efek (US-1905 AC4; pola `3125`).
- AC9. Given pesanan dibatalkan, When HR membuka daftar atau detail pesanan dan invoice, Then status "Dibatalkan" tampil di keduanya, blok "Cara membayar" tidak tampil, dan undangan peserta tidak dikirim untuk pesanan itu (catatan US-1908).

Tidak ada email pembatalan di rilis ini, karena tidak diminta `[KEPUTUSAN-1434]`.

---

## 5. Perubahan story yang sudah ada

AC yang berubah ditandai "(CR-051)" di PRD. AC yang tidak disebut di bawah tetap.

### 5.1 US-1906 Pesan layanan korporat

Teks story (CR-051): "Sebagai HR, saya ingin memesan paket lewat langkah-langkah berurutan dengan memilih lokasi dan grup peserta, agar pesanan mudah dibuat dan pesertanya tidak salah." Rujukan ditambah US-1918, US-1919, CR-051.

| AC | Perubahan | Isi baru (ringkas; teks lengkap di PRD) |
| --- | --- | --- |
| AC1 | Diubah | Jumlah peserta = jumlah orang unik dari gabungan anggota grup terpilih, dihitung server; kurang dari minimal tetap diterima dan ditagih sebesar minimal dengan peringatan (KEPUTUSAN-737); lebih dari maksimal ditolak `3121` (KEPUTUSAN-576, KEPUTUSAN-1143) |
| AC1a | Baru | Wizard empat langkah, penanda langkah, Kembali/Lanjut, isian tetap saat kembali; "Buat pesanan" membuka langkah 1; tombol pesan di katalog membuka langkah 2 dengan paket terpilih |
| AC1b | Baru | Pratinjau gabungan (nama, kontak tersamar, grup asal, total) sebelum ringkasan; total ditandai bila di luar minimal/maksimal; orang di dua grup tampil sekali |
| AC1e | Baru | Pilihan bawaan "Semua peserta": semua peserta aktif perusahaan, tanpa duplikat, dengan pratinjau dan pemeriksaan minimal/maksimal yang sama; himpunan dihitung server saat pratinjau dan dihitung ulang saat konfirmasi (`[USER]` U-13, KEPUTUSAN-1438) |
| AC1c | Baru (negatif) | Grup perusahaan lain = 404 untuk seluruh permintaan; grup terhapus = 404 dan HR diminta memilih ulang; gabungan nol orang ditolak; grup kosong tidak dapat dipilih |
| AC1d | Baru (negatif) | Jumlah peserta dari klien ditolak sebagai isian tidak dikenal; jumlah hanya dari server |
| AC2 | Diubah | Konfirmasi juga menyimpan snapshot peserta dan nama grup di transaksi yang sama; perubahan peserta/grup sesudahnya tidak mengubah pesanan maupun invoice |
| AC4 | Diubah | Bila anggota grup berubah antara pratinjau/ringkasan dan konfirmasi, konfirmasi ditolak, pratinjau terbaru ditampilkan, dan HR harus menyetujui ulang |
| AC6 | Diubah | Tidak ada penggantian peserta atau perubahan jumlah setelah konfirmasi; perubahan lewat pembatalan pesanan oleh HR selama "Menunggu pembayaran" + pesanan pengganti (US-1920, `[USER]` U-10). Setelah dibayar tidak ada pembatalan di rilis ini. Penetapan tanggal tetap PT-63 |

AC3 dan AC5 tetap.

### 5.2 US-1907 Unggah daftar peserta

Teks story (CR-051): "Sebagai HR, saya ingin mengunggah daftar peserta dari Excel/CSV ke daftar peserta perusahaan, opsional langsung ke satu grup, agar tidak mengetik peserta satu per satu."

| AC | Perubahan | Isi baru (ringkas) |
| --- | --- | --- |
| AC1 | Diubah | Unggah dari menu Peserta, bukan dari pesanan; kolom ditambah nomor induk karyawan (opsional); NIK mengikuti US-1918 AC6 (nonaktif sampai PT-66); opsional memilih satu grup tujuan |
| AC2 | Diubah | Baris valid masuk ke daftar peserta perusahaan (dan grup bila dipilih) di satu transaksi; E-18 mencatat jumlah dan ID grup tujuan, tanpa isi baris |
| AC5 | Diubah | Ganda dalam berkas tetap ditandai ganda. Baris yang cocok dengan peserta perusahaan yang belum dihapus (email, nomor HP, nomor induk karyawan, atau NIK blind index) tidak membuat peserta baru; bila grup tujuan dipilih, peserta tersimpan dimasukkan ke grup itu; data tersimpan tidak ditimpa dan perbedaan data ditandai di pratinjau (`[USER]` U-11, KEPUTUSAN-1431). Baris yang pengenalnya menunjuk dua peserta berbeda ditandai galat (KEPUTUSAN-1433) |
| AC8 | Diubah | Isolasi mencakup grup tujuan milik perusahaan lain (404) |
| AC9 | Diganti | Impor tidak dibandingkan dengan jumlah peserta pesanan mana pun; jumlah pesanan dihitung dari grup di wizard (US-1906 AC1). Rujukan PT-63 untuk AC ini gugur |
| AC14 | Baru | Grup tujuan opsional; grup perusahaan lain atau terhapus = 404 sebelum berkas diproses; anggota baru masuk grup di transaksi konfirmasi impor |
| AC15 | Baru | Kolom nomor induk karyawan opsional, aturan `[KEPUTUSAN-1429]`, ganda dalam berkas atau dengan peserta perusahaan ditandai per baris |

AC3, AC4, AC6, AC7, AC10–AC13 tetap. Kode yang sudah ada (`crates/participant-import`, slice 1) tetap dipakai; yang berubah adalah pemanggil dan satu field baru (§6.7).

### 5.3 US-1908 Undangan peserta (catatan, tanpa rancang ulang)

- Undangan dikirim ke **daftar peserta beku pesanan** (snapshot US-1906 AC2), memakai email di snapshot, bukan data peserta terkini `[USER]` U-6.
- AC1b ("jumlah undangan aktif tidak melebihi jumlah peserta pesanan") memakai jumlah snapshot.
- Hal yang diputuskan saat US-1908 dirinci, bukan di CR ini:
  - peserta yang sudah tertaut lewat pesanan sebelumnya: apakah pesanan berikutnya butuh undangan baru (persetujuan berbagi tetap per pesanan, ADR-028 butir 3);
  - koreksi email salah ketik di snapshot sebelum undangan diterima (berkaitan dengan Q51-4).
- Pesanan yang dibatalkan (US-1920) tidak mendapat undangan; bila undangan sudah terkirim sebelum pembatalan (waktu kirim PT-63), undangan aktif dibatalkan. Rinciannya diputuskan saat US-1908 dirinci.

### 5.4 Story lain yang tersentuh (tanpa perubahan AC)

- US-1904 AC3: daftar objek isolasi ("perusahaan, anggota HR, pesanan, peserta, batch impor, invoice, atau rekap") kini juga berlaku untuk grup peserta; ditegakkan lewat US-1919 AC9.
- US-1909: baris invoice tetap tanpa nama peserta (AB-87); jumlah ditagih tetap maks(jumlah, minimal). Selain koreksi oleh Keuangan (AC2), invoice kini juga dapat dibatalkan **tanpa pengganti** sebagai akibat pembatalan pesanan oleh HR (US-1920); jalur Keuangan tidak berubah.
- US-1912, US-1917: membaca peserta dari snapshot pesanan.

---

## 6. Dampak

### 6.1 Model data (sketsa, belum dimigrasi) `[KEPUTUSAN-1419]`

Semua tabel di skema `app`, modul `korporat`, PK UUIDv7, snake_case, FK tanpa `CASCADE`, tanpa RLS (isolasi aplikasi, ADR-012 butir 5, ADR-028 butir 1). Rincian kolom, constraint, index, hak role, dan retensi ditetapkan di task migrasi dengan review DBA dan keamanan, seperti tabel A20 lain `[DOK: 04-data-dictionary.md]` A20.

| Tabel | Kelas | Isi utama | Catatan |
| --- | --- | --- | --- |
| `corporate_participant` | M | `corporate_client_id`; `full_name`, `email` (huruf kecil), `phone` (+62), `birth_date`, `employee_number` (Anonimkan); `nik_enc`, `nik_bidx`, `nik_bidx_key_version`, `nik_last4` (NULL, semua-atau-tidak); `anonymized_at`; STD-M (soft delete) | Sudah dirancang di DD A20; CR-051 menambah `employee_number`. UQ parsial per perusahaan `WHERE deleted_at IS NULL` untuk `email`, `phone`, `lower(employee_number)`, `nik_bidx` (masing-masing bila tidak NULL) `[KEPUTUSAN-1420]`. CHECK minimal satu dari `email`/`phone`. UQ `(id, corporate_client_id)` sebagai sasaran FK komposit |
| `corporate_participant_group` | M | `corporate_client_id`, `name` 1–100 setelah `btrim`; STD-M | UQ parsial `(corporate_client_id, lower(name)) WHERE deleted_at IS NULL`; UQ `(id, corporate_client_id)` |
| `corporate_participant_group_member` | M | `corporate_client_id`, `corporate_participant_group_id`, `corporate_participant_id`; STD-M | FK komposit `(group_id, corporate_client_id)` dan `(participant_id, corporate_client_id)`, sehingga anggota dan grup lintas perusahaan ditolak database. UQ parsial `(group_id, participant_id) WHERE deleted_at IS NULL`. Banyak-ke-banyak `[USER]` U-3 |
| `corporate_order_participant` | **MS** (berubah dari T, K-3) | `corporate_order_id`, `corporate_client_id`, `corporate_participant_id`, salinan `full_name`, `email`, `phone`, `birth_date`, `employee_number`, `nik_enc`/`nik_last4` bila ada, `anonymized_at` | Ditulis sekali di transaksi konfirmasi; `rs_app` S, I (tanpa UPDATE); `rs_privacy_worker` UPDATE per kolom Anonimkan (pola `order_personal_snapshot`, `[DOK: 05-physical-schema.md]` §4.4). UQ `(corporate_order_id, corporate_participant_id)`. FK komposit ke pesanan `(corporate_order_id, corporate_client_id)` |
| `corporate_order_group_snapshot` | T | `corporate_order_id`, `corporate_client_id`, `corporate_participant_group_id`, `group_name` saat konfirmasi | Untuk menampilkan "grup yang dipilih" di detail pesanan setelah grup diganti nama atau dihapus. Tanpa data pribadi |
| `participant_import_batch` | L | Rujukan "Pesanan" diganti `corporate_participant_group_id` (opsional, grup tujuan) | Rancangan DD A20 berubah |
| `corporate_order` | T (sudah ada) | `participant_count` tetap, kini diisi hitungan server | Tanpa migrasi kolom. Pesanan sebelum CR-051 (hanya data demo dan uji) tidak punya snapshot `[KEPUTUSAN-1427]` |

Pembatalan pesanan (US-1920) tidak menambah tabel: memakai riwayat status `corporate_order_status_event`/`corporate_order_state` (transisi Menunggu pembayaran → Dibatalkan, `actor_type = corporate_admin`) dan riwayat status invoice yang sudah ada. Kode alasan baru di invoice (`order_cancelled`) dan di pesanan (`cancelled_by_company`) menambah daftar tertutup KEPUTUSAN-1326; bila daftar itu ditegakkan CHECK database, perluasannya lewat migrasi *expand* dengan review DBA `[KEPUTUSAN-1434]`.

NIK di snapshot dienkripsi ulang dengan DEK wadah `corporate_participant_identity` milik peserta, dengan AAD per baris (pola KEPUTUSAN-903), sehingga pemusnahan DEK peserta ikut memusnahkan NIK di snapshot. Rinciannya diputuskan di review keamanan task P4; selama NIK nonaktif (K-2) kolom ini selalu NULL.

### 6.2 API dan BFF (sketsa) `[KEPUTUSAN-1419]` `[KEPUTUSAN-1423]`

Pola mengikuti endpoint yang ada: `PUT` untuk ubah, `POST .../delete` untuk hapus lunak beralasan, cursor + `limit` 1–100 bawaan 20 `[DOK: apps/rs-backend/src/modules/catalog/http.rs]` `[DOK: apps/rs-backend/src/modules/corporate/order/dto.rs]`. Semua di `/v1/corporate/*`, perusahaan dari sesi (`CorporateScope`), objek perusahaan lain `404` `3001`, setiap endpoint masuk harness isolasi (ADR-028 butir 1). BFF `web/korporat` sudah meneruskan semua path `v1/corporate/` `[DOK: web/korporat/src/lib/server/bff.ts]` `allowedApiPrefixes`; yang perlu diperbarui hanya tabel pesan kode respons BFF dan `amplop.ts` bila ada kode baru.

| Endpoint | Fungsi | Story |
| --- | --- | --- |
| `GET /v1/corporate/participants?q=&group_id=&ungrouped=&cursor=&limit=` | Daftar, cari, filter | US-1918 AC1–AC2 |
| `POST /v1/corporate/participants` | Tambah (opsional `group_ids`) | US-1918 AC3–AC6, AC13 |
| `GET /v1/corporate/participants/{corporate_participant_id}` | Detail (E-05) | US-1918 AC7 |
| `PUT /v1/corporate/participants/{corporate_participant_id}` | Ubah (dengan token versi) | US-1918 AC8–AC9 |
| `POST /v1/corporate/participants/{corporate_participant_id}/delete` | Hapus lunak (`reason`) | US-1918 AC10 |
| `GET /v1/corporate/participant-groups` | Daftar grup + jumlah anggota | US-1919 AC1 |
| `POST /v1/corporate/participant-groups` | Buat grup | US-1919 AC2–AC3 |
| `PUT /v1/corporate/participant-groups/{group_id}` | Ganti nama | US-1919 AC4 |
| `POST /v1/corporate/participant-groups/{group_id}/delete` | Hapus lunak | US-1919 AC7 |
| `GET /v1/corporate/participant-groups/{group_id}/members` | Anggota (paging, cari) | US-1919 AC8 |
| `POST /v1/corporate/participant-groups/{group_id}/members` | Tambah anggota (≤ 500 ID) | US-1919 AC5 |
| `POST /v1/corporate/participant-groups/{group_id}/members/remove` | Keluarkan anggota (≤ 500 ID) | US-1919 AC6 |
| `POST /v1/corporate/order-participant-previews` | Pratinjau gabungan: `catalog_item_id`, `participant_group_ids` atau `all_participants: true` (tepat salah satu) → total, status minimal/maksimal, `participant_set_version`, halaman daftar | US-1906 AC1b, AC1c, AC1e |
| `POST /v1/corporate/order-quotes` (berubah) | `participant_count` diganti pilihan peserta yang sama dengan pratinjau + `participant_set_version` | US-1906 AC1, AC1d, AC1e |
| `POST /v1/corporate/orders/{corporate_order_id}/cancel` | Batalkan pesanan + invoice berlaku dalam satu transaksi beraudit; idempoten | US-1920 |
| `POST /v1/corporate/orders` (berubah) | Sama; menulis snapshot di transaksi konfirmasi | US-1906 AC2, AC4 |
| `GET /v1/corporate/orders/{id}/participants` | Daftar snapshot pesanan (paging) | US-1906 AC2, KR-34 |
| Impor (US-1907 slice 2) | Upload slot, pratinjau, konfirmasi, batal; opsional `participant_group_id` | US-1907 AC1, AC2, AC14 |

Kode respons baru yang diperkirakan (nomor dipilih dari registry `docs/05-response-codes.md` saat task, agar tidak bertabrakan dengan pekerjaan paralel): peserta ganda per field; nama grup ganda; daftar peserta berubah sejak pratinjau/ringkasan (pola `3123`); versi data peserta sudah berganti. Kode yang dipakai ulang: `1001` (validasi isian), `3001` (tidak ada atau milik perusahaan lain), `3121` (melebihi maksimal paket).

### 6.3 Halaman web korporat

| Halaman (usulan rute) | Isi | Brief desain |
| --- | --- | --- |
| `/peserta` | Daftar, cari, filter grup, tombol Tambah peserta, Impor berkas, Kelola grup; menu Peserta aktif (sebelumnya "segera hadir") | KR-34 disesuaikan ke tingkat perusahaan |
| `/peserta/tambah`, `/peserta/[id]` | Formulir tambah; detail + ubah + hapus | KR-33, KR-35 disesuaikan |
| `/peserta/impor` | Unggah, pratinjau, hasil impor, pilihan grup tujuan | KR-30–KR-32 dipakai ulang |
| `/peserta/grup`, `/peserta/grup/[id]` | Daftar grup; detail grup dengan anggota, ganti nama, hapus, tambah/keluarkan anggota | Baru (belum ada di brief) |
| `/pesanan/baru` | Wizard 4 langkah; `?paket=` membuka langkah 2 | KR-22 + KR-23 digabung ke wizard; komponen penanda langkah sesuai KR-22 `[DOK: design/brief-web-korporat.md]` |
| `/pesanan` | Tombol "Buat pesanan" di kepala halaman dan di keadaan kosong | KR-25 |
| `/pesanan/[id]` | Tab peserta dari snapshot dan grup yang dipilih; tombol "Batalkan pesanan" (hanya saat Menunggu pembayaran, dengan dialog) dan "Buat pesanan pengganti" setelah dibatalkan (US-1920) | KR-26 |
| `/pesanan/[id]/dibuat` | Tombol "Unggah peserta" (nonaktif, KEPUTUSAN-1374) diganti "Lihat peserta pesanan" | KR-24 |

Rute final mengikuti pola `web/korporat` saat task.

**Arah visual (U-12).** User menyetujui arah visual mockup web korporat: "selebihnya desain ini oke, lanjutkan" `[USER]` Telegram 2026-12-07 01:27 UTC. Rujukan desainnya adalah audit visual dan mockup (`audit.md`, `mockup-pesanan`, `mockup-wizard`, `mockup-peserta`, `mockup-beranda`, `mockup-beranda-belum-aktif`, `mockup.css`) di folder scratchpad sesi `/tmp/claude-1000/-home-arudev-ruang-sehat-Rumah-Sehat/ce745aca-4a58-465a-ac50-fb296c35302f/scratchpad/desain-korporat/` `[DOK: scratchpad desain-korporat/audit.md]`. Isi yang dipakai CR-051:
- kerangka 240/56 px dengan logo di kepala, PageHeader dengan tombol "Buat pesanan", tabel dengan toolbar cari/filter/paginasi, EmptyState, Dialog untuk aksi destruktif, Stepper 4 langkah dan RadioCard untuk wizard (audit temuan #1–#15);
- menu Peserta dengan panel grup (`mockup-peserta`) dan langkah Peserta wizard (`mockup-wizard`);
- masking kontak `budi.s***@contoh.co.id`, `0812****7788` di mockup sejalan dengan KEPUTUSAN-1422; bentuk masking final mengikuti KEPUTUSAN-1422.

Folder scratchpad tidak tahan lama: dapat terhapus saat reboot atau pembersihan. Sebelum P2 dimulai, audit dan mockup perlu disalin ke `docs/design/` dan dirujuk dari `docs/design/brief-web-korporat.md` (tugas orkestrator; bagian P2 (c)). Label teks di layar mengikuti PRD, yaitu "Grup", bukan "Kelompok" seperti di mockup `[KEPUTUSAN-1437]`. Usulan audit yang mengubah nilai design guideline (G1–G5: font judul, latar badge sukses, radius, ikon Material Symbols) **tidak** termasuk persetujuan ini dan tetap diajukan terpisah, karena audit sendiri menandainya "tidak diterapkan diam-diam".

**Watermark (U-12).** "silhouette besar logo ruang sehat ditiap page... pojok kanan bawah, jadi seperti watermark" `[USER]` Telegram 2026-12-07 01:27 UTC. Penerapan `[KEPUTUSAN-1436]`:
- dipasang sekali di kerangka semua halaman terautentikasi `web/korporat` (bukan per halaman), di pojok kanan bawah area isi, besar, satu warna (siluet);
- sumbernya berkas logo resmi `docs/design/aset/logo-ruang-sehat.svg` tanpa digambar ulang; bentuk siluet dibuat dengan CSS mask satu warna token, bukan berkas logo baru;
- dekoratif: tersembunyi dari pembaca layar, tidak menangkap klik (`pointer-events: none`), di belakang isi;
- teks yang menimpa watermark tetap lulus pemeriksaan kontras proyek (`pnpm kontras`, design guideline), sehingga opasitasnya dipilih dari hasil pemeriksaan itu, bukan dikarang;
- tidak ikut tercetak, dan diperkecil atau disembunyikan di layar sempit bila menutupi isi;
- halaman masuk Keycloak (tema korporat CR-044, desain user) dan halaman publik tidak diubah tanpa permintaan user.

Layar grup belum punya desain user di luar `mockup-peserta`; penyimpangan dari KR yang sudah ada ditanyakan ke user, tidak diputuskan sendiri.

### 6.4 Audit trail `[KEPUTUSAN-1421]`

| Aksi | Event | Isi (tanpa password, token, OTP, nilai PII) |
| --- | --- | --- |
| Tambah peserta | E-18 `corporate_participant_created` | ID peserta, ID grup; subjek = `corporate_participant` (ADR-028 butir 7) |
| Ubah peserta | E-18 `corporate_participant_updated` | Nama field yang berubah, tanpa nilai |
| Buka detail peserta | E-05 | Sebelum data dikirim; penolakan dicatat gagal |
| Hapus peserta | E-16 `corporate_participant_deleted` | Kode alasan |
| Buat/ganti nama grup | E-18 `corporate_participant_group_created` / `_renamed` | ID grup; nama grup tidak dicatat |
| Tambah/keluarkan anggota | E-18 `corporate_participant_group_members_added` / `_removed` | ID grup, jumlah |
| Hapus grup | E-16 `corporate_participant_group_deleted` | Kode alasan, jumlah keanggotaan yang ikut berakhir |
| Konfirmasi impor | E-18 (sudah ada di US-1907 AC2) | Jumlah valid/galat/ganda, ID grup tujuan |
| Konfirmasi pesanan | E-09 (sudah ada) | Ditambah jumlah peserta snapshot |
| Batalkan pesanan (US-1920) | E-09 status pesanan + E-08 pembatalan invoice (pola `cancelled_event` Paket 5a) | ID pesanan dan invoice, status asal dan tujuan, kode alasan, bertenant perusahaan; tanpa nominal dan rekening; kiriman ulang tanpa event baru |
| Akses objek perusahaan lain | Gagal (KU-03) | Tanpa isi |

Nama event final dipilih di task mengikuti katalog event modul. PRD §7.1 E-18 diperluas dengan "perubahan data peserta dan grup oleh HR" (catatan di PRD).

### 6.5 Pelindungan data pribadi

- Data peserta (nama, kontak, tanggal lahir, nomor induk karyawan) adalah data pribadi; keikutsertaan diperlakukan sensitif sampai L-08/L-18 menjawab (BR-145) `[DOK: 02-brd.md]` BR-145.
- NIK: tiga bentuk ADR-013 butir 4, wadah `corporate_participant_identity` (ADR-028 butir 4), HR hanya melihat 4 digit terakhir; nonaktif sampai PT-66 (K-2).
- Nomor induk karyawan: data pribadi berupa pengenal, disimpan tanpa enkripsi aplikasi agar dapat dicari, kolom Anonimkan; tidak dikirim ke rekanan kecuali L-17 menetapkannya sebagai data minimal (ADR-028 butir 5).
- Kontak di daftar dan pratinjau ditampilkan tersamar; detail lengkap hanya di halaman detail dengan E-05 `[KEPUTUSAN-1422]`.
- Nama grup adalah teks bebas HR. Risiko: HR menamai grup dengan informasi kesehatan (misalnya hasil pemeriksaan). Mitigasi: petunjuk di formulir "Jangan memakai informasi kesehatan sebagai nama grup"; nama grup tidak pernah dikirim ke peserta (undangan), rekanan, atau baris invoice `[KEPUTUSAN-1424]`. Penilaiannya masuk DPIA (BR-110, gerbang G-26).
- Penyimpanan di browser: daftar peserta dan pratinjau hanya di memori halaman, tidak di `localStorage`/`sessionStorage`; respons `no-store` `[KEPUTUSAN-1422]`.
- Retensi `corporate_participant`, keanggotaan, dan snapshot: `[TIDAK DIKETAHUI]` (PT-24; data peserta tak tertaut PT-71). Anonimisasi lewat pekerja privasi (ADR-013 butir 5).
- Data peserta nyata diblokir sampai L-17 dan G-26 (ADR-028 Konsekuensi; TD-144).

### 6.6 Dokumen lain yang diperbarui di paket kerja

| Dokumen | Perubahan | Paket |
| --- | --- | --- |
| `docs/04-data-dictionary.md` A20 | Tabel §6.1, perubahan kelas `corporate_order_participant`, `participant_import_batch` | P1, P3, P4, P5 |
| `docs/05-response-codes.md`, ADR-034 daftar kode, `amplop.ts`, tabel BFF | Kode baru §6.2 | P1, P3, P4 |
| `openapi/korporat.json` | Endpoint §6.2 | P1, P3, P4, P5 |
| `docs/design/brief-web-korporat.md` | KR-22–KR-26, KR-30–KR-35 ke menu Peserta dan wizard; layar grup baru | P2, P3, P4 |
| `web/e2e/korporat-pesan.spec.ts` | PS-1..PS-5 memakai wizard dan grup, bukan jumlah ketik | P4 |
| `docs/traceability.md` | US-1918, US-1919 (paket ini); test dan berkas kode di setiap paket | Semua |

### 6.7 Dampak ke kode yang sudah ada (deskripsi saja)

- `apps/rs-backend/src/modules/corporate/order/`: `CorporateOrderQuoteRequest` dan `CorporateOrderConfirmRequest` (`dto.rs`) mengganti `participant_count` dengan `participant_group_ids`; `quote.rs`/`confirm.rs` menghitung gabungan di transaksi dan memasukkan sidik himpunan peserta ke `quote_version` (pola KEPUTUSAN-1221); konfirmasi menulis snapshot bersama pesanan, harga terkunci, dan invoice.
- `crates/participant-import`: tambah field dan header nomor induk karyawan (`HeaderNames`, `Participant`, `Field`); `NikPolicy::Discard` dipakai sampai PT-66; pemeriksaan ganda terhadap peserta tersimpan tetap di pemanggil (komentar `lib.rs` baris 21 "Duplikat terhadap peserta di pesanan yang sama" diubah menjadi "di perusahaan yang sama").
- `web/korporat`: `FormPesanan.tsx` dirombak menjadi wizard; menu Peserta di navigasi dan Beranda berubah dari "segera hadir" menjadi tautan (test `komponen.test.tsx`, `beranda.test.tsx` ikut berubah); `KatalogKorporat.tsx` tetap memakai `ruteBuatPesanan(id)`.
- Tidak ada migrasi data: tabel peserta belum ada di `db/migrations/app` (pencarian `corporate_participant` tanpa hasil, 2026-12-07).
- `apps/rs-backend/src/modules/corporate/billing/domain.rs`: `actor_may` saat ini hanya mengizinkan `RsAdmin` ke Dibatalkan (test `only_documented_actors_may_move_an_invoice`). US-1920 menambah izin HR yang hanya dapat dipakai jalur pembatalan pesanan, bukan endpoint invoice lain; `CancelReason` mendapat kode baru. `order/domain.rs` mendapat transisi Menunggu pembayaran → Dibatalkan untuk pelaku HR (menutup sebagian TD-350) `[KEPUTUSAN-1434]`.

### 6.8 Keputusan terkait di luar lingkup CR-051: Beranda dasbor (Q-B1)

User memutuskan Beranda perusahaan Aktif menjadi dasbor sesuai `mockup-beranda` `[USER]` Telegram 2026-12-07 01:28 UTC "Q-B1 A" `[KEPUTUSAN-1439]`:
- tombol utama "Buat pesanan";
- ubin ringkasan (pesanan per status, jadwal terdekat, peserta);
- pesanan terbaru;
- invoice yang perlu dibayar;
- "Undang rekan HR" menjadi tautan di kartu Tim HR.

Keputusan ini **membalik KEPUTUSAN-431** (Beranda satu kartu, satu tombol, kartu angka dihapus) dan **KEPUTUSAN-440** (`[USER]` CR-039 Q1 = A: satu tombol utama "Undang rekan HR"). Keadaan perusahaan yang belum Aktif tetap mengikuti KEPUTUSAN-431 (`mockup-beranda-belum-aktif`).

Kaitan dengan CR-051:
- ubin "Peserta" memakai data US-1918/US-1919 (jumlah peserta aktif dan grup), jadi ubin itu baru dapat dibangun setelah P1/P3;
- tombol "Buat pesanan" membuka wizard US-1906 (P4).

Prasyarat server: ubin jumlah per status dan jadwal terdekat butuh **endpoint ringkasan pesanan di server**. Angka tidak boleh dihitung dari halaman pertama `GET /v1/corporate/orders`, karena endpoint itu hanya berbasis kursor tanpa saringan status dan tanpa hitungan (audit desain, pembaruan Beranda; TD-351). "Invoice perlu dibayar" juga butuh saringan status di server bila daftar melebihi satu halaman. Nama HR untuk sapaan belum punya endpoint (F1-T108). Pekerjaan Beranda tidak dihitung dalam estimasi CR-051 (§9); diukur sebagai task tersendiri oleh orkestrator.

---

## 7. Keputusan teknis CR-051

| ID | Ringkas |
| --- | --- |
| KEPUTUSAN-1419 | Model data §6.1 dan sketsa endpoint/halaman §6.2–§6.3; `corporate_order_participant` menjadi MS; tabel snapshot grup pesanan |
| KEPUTUSAN-1420 | Keunikan per perusahaan di antara peserta yang belum dihapus: email (huruf kecil), nomor HP (+62), nomor induk karyawan (tanpa beda huruf), NIK blind index; ditolak per field tanpa membuka data peserta lain |
| KEPUTUSAN-1421 | Pemetaan audit §6.4 |
| KEPUTUSAN-1422 | Tampilan: kontak tersamar di daftar dan pratinjau; urut nama; cari nama/email/HP/nomor induk karyawan; NIK tidak dapat dicari; tanpa penyimpanan browser; `no-store` |
| KEPUTUSAN-1423 | Mekanisme pratinjau, ringkasan, dan konfirmasi berbasis grup; sidik himpunan peserta; kode "daftar peserta berubah" |
| KEPUTUSAN-1424 | Batas: nama grup 1–100 dan unik per perusahaan; ≤ 50 grup per pesanan; ≤ 500 ID per kiriman anggota; tanpa batas anggota per grup selain 100.000; grup kosong tampil tetapi tidak dapat dipilih; gabungan nol ditolak; petunjuk nama grup tanpa informasi kesehatan |
| KEPUTUSAN-1425 | Impor: perilaku sementara sebelum Q51-2 (baris yang cocok ditandai ganda); **digantikan KEPUTUSAN-1431/1433**. Grup tujuan opsional dipilih dari grup yang ada atau dibuat di alur yang sama (tetap berlaku) |
| KEPUTUSAN-1426 | Hapus lunak peserta dan grup ikut mengakhiri keanggotaan di transaksi yang sama; snapshot tidak tersentuh; dialog hapus menyebut jumlah pesanan aktif; tanpa UI pemulihan; token versi untuk ubah |
| KEPUTUSAN-1427 | Pesanan sebelum CR-051 (demo/uji) tanpa snapshot dan tanpa backfill; detail menampilkan keterangan |
| KEPUTUSAN-1428 | NIK nonaktif sampai PT-66; kolom dibuat NULL; bila kelak ada paket wajib NIK, anggota tanpa NIK ditandai di pratinjau dan konfirmasi ditolak gagal-tertutup |
| KEPUTUSAN-1429 | Nomor induk karyawan: opsional, 1–50 karakter setelah dipangkas, huruf/angka/`-`/`.`/`/`/`_`; tidak pernah disingkat "NIK" di UI atau API (`employee_number`); header usulan `nomor_induk_karyawan` (pola KEPUTUSAN-721) |
| KEPUTUSAN-1430–1432, 1438 | Keputusan user U-10 (Q51-1 A), U-11 (Q51-2 A), U-12 (arah desain + watermark), U-13 (Q51-3 B) |
| KEPUTUSAN-1433 | Pencocokan baris impor dengan peserta tersimpan: semua pengenal yang terisi di baris harus menunjuk satu peserta yang sama; menunjuk dua peserta = galat baris; data berbeda (nama, tanggal lahir) ditandai "data berbeda, tidak diubah"; tanpa grup tujuan, baris itu dihitung "sudah terdaftar" tanpa perubahan |
| KEPUTUSAN-1434 | Mekanisme pembatalan pesanan US-1920: satu transaksi beraudit, kunci pesanan lalu invoice berlaku; ditolak bila status bukan Menunggu pembayaran atau ada alokasi pembayaran; HR ditambahkan sebagai pelaku pembatalan invoice hanya di jalur ini; kode alasan `cancelled_by_company`/`order_cancelled`; idempoten; tanpa email |
| KEPUTUSAN-1435 | Pesanan pengganti: wizard diisi dari pesanan batal (paket, lokasi, grup), harga dihitung ulang, tanpa relasi tersimpan pesanan lama–baru |
| KEPUTUSAN-1436 | Penerapan watermark §6.3 |
| KEPUTUSAN-1437 | Label UI "Grup" (sesuai PRD dan kata user "group"), bukan "Kelompok" di mockup |
| KEPUTUSAN-1439 | Beranda dasbor perusahaan Aktif (Q-B1 A), membalik KEPUTUSAN-431 dan KEPUTUSAN-440; di luar lingkup CR-051 (§6.8) |

Rincian alasan dan opsi di `docs/decision-log.md`.

---

## 8. Pertanyaan terbuka

### 8.1 Untuk user (bisnis)

| No | Pertanyaan `[TIDAK DIKETAHUI]` | Pilihan | Rekomendasi dari sudut HR ("tidak mau ribet") | Dibutuhkan paling lambat |
| --- | --- | --- | --- | --- |
| Q51-1 | Pembatalan pesanan oleh perusahaan (bagian PT-63). Tanpa ini, keputusan U-7 berarti peserta dan jumlah peserta **tidak dapat diubah sama sekali** setelah konfirmasi (K-1) | A: HR membatalkan sendiri selama pesanan masih "Menunggu pembayaran"; invoice ikut dibatalkan otomatis; HR membuat pesanan pengganti lewat wizard. B: hanya lewat Layanan Pelanggan atau Keuangan. C: tidak ada pembatalan di Fase 1 | **A.** HR yang salah memilih grup bisa langsung membetulkan sendiri sebelum membayar, tanpa menelepon siapa pun. Setelah dibayar, tetap lewat Layanan Pelanggan (refund ikut PT-63) | **Dijawab: A (rekomendasi) `[USER]` Telegram 2026-12-07 00:52 UTC, KEPUTUSAN-1430**; tanpa pembatalan setelah pembayaran (refund). Dibangun di US-1920 |
| Q51-2 | Unggahan berisi orang yang sudah ada di daftar peserta (email, HP, nomor induk karyawan, atau NIK sama) | A: orang itu tidak dibuat ulang; bila grup tujuan dipilih, ia dimasukkan ke grup itu; data tersimpan tidak ditimpa; perbedaan data ditandai di pratinjau. B: baris dilewati sebagai ganda (perilaku sekarang); HR memasukkan ke grup secara manual. C: data tersimpan ditimpa data berkas | **A.** HR cukup mengunggah satu berkas "Divisi A" berisi semua anggotanya, termasuk yang sudah terdaftar, dan semuanya masuk grup tanpa langkah tambahan. Data lama tidak berubah diam-diam | **Dijawab: A (rekomendasi) `[USER]` Telegram 2026-12-07 00:53 UTC, KEPUTUSAN-1431** |
| Q51-3 | Pilihan "Semua peserta" di langkah Peserta wizard | A: hanya grup buatan HR (untuk semua karyawan, HR membuat grup sendiri). B: tersedia pilihan bawaan "Semua peserta" di samping grup. C: B, ditambah memilih orang satu per satu | **B.** Pesanan MCU tahunan untuk seluruh karyawan cukup satu klik, tanpa harus memelihara grup "Semua karyawan" setiap ada karyawan baru | **Dijawab: B (rekomendasi) `[USER]` Telegram 2026-12-07 01:28 UTC "Q51-3 B", KEPUTUSAN-1438** |
| Q51-4 | Data peserta salah (misalnya email salah ketik) di pesanan yang sudah dikonfirmasi | A: snapshot ketat; perbaikan hanya lewat pembatalan + pesanan pengganti (bacaan ketat U-6/U-7). B: HR boleh memperbaiki email/nomor HP orang yang sama di pesanan selama undangannya belum diterima; jumlah dan orangnya tetap, perbaikan tercatat sebagai entri koreksi | **B.** Salah ketik satu email tidak memaksa HR membatalkan pesanan dan invoice; tetap tidak bisa mengganti orang atau mengubah jumlah, sesuai U-7 | **Masih terbuka.** Sebelum US-1908 |

Catatan (bukan pertanyaan baru): aktivasi NIK peserta menunggu PT-66, dan aturan kapan NIK diterima di menu Peserta akan menyentuh ADR-028 butir 5 (K-2). Pertanyaan itu diajukan bersama PT-66.

### 8.2 Teknis (sudah diputuskan penyusun, dapat dibatalkan)

| Butir | Keputusan |
| --- | --- |
| Batas anggota per grup | Tanpa batas khusus selain 100.000 (sama dengan CHECK `participant_count`); ukuran pesanan dibatasi maksimal paket `[KEPUTUSAN-1424]` |
| Grup kosong di wizard | Tampil dengan keterangan "0 peserta" dan tidak dapat dipilih; gabungan nol ditolak `[KEPUTUSAN-1424]` |
| Anggota tanpa NIK untuk paket wajib NIK | Ditandai di pratinjau, konfirmasi ditolak sampai NIK dilengkapi atau orang itu dikeluarkan dari grup; berlaku setelah PT-66 `[KEPUTUSAN-1428]` |
| Anggota grup berubah di tengah wizard | Konfirmasi ditolak dengan kode "daftar peserta berubah", pratinjau baru tampil `[KEPUTUSAN-1423]` |
| Pesanan lama tanpa snapshot | Tidak di-backfill `[KEPUTUSAN-1427]` |

---

## 9. Estimasi effort

Metode: kelas story `[KEPUTUSAN-178]` (S = 6, M = 12, L = 21 jam-task), dengan cara CR-047 `[KEPUTUSAN-531]`; satu jam-task mencakup `scripts/verify.sh` dan satu putaran review `[ASUMSI-01]`. Rentang ±25% mengikuti praktik CR-048 `[KEPUTUSAN-658]`. Porsi mobile nol (semua layar di `web/korporat`).

| Butir | Kelas | Jam-task | Dasar |
| --- | --- | --- | --- |
| US-1918 baru | L | 21 | Skema baru dengan kolom terenkripsi (dinonaktifkan) dan empat UQ parsial, lima endpoint dengan harness isolasi, tiga halaman, E2E |
| US-1919 baru | M | 12 | Dua tabel, tujuh endpoint sederhana, dua halaman, E2E |
| US-1906 perubahan | L | 21 | Endpoint pratinjau (termasuk "Semua peserta"), perubahan ringkasan/konfirmasi (T1 harga), tabel snapshot, wizard web, revisi E2E PS-1..PS-5 |
| US-1907 perubahan | S | 6 + 3 | Selisih terhadap rencana US-1907 (21 jam-task, sudah dihitung CR-047): sasaran master + grup, kolom baru; perbandingan dengan pesanan hilang. +3 untuk pencocokan peserta tersimpan dan penambahan ke grup (U-11, KEPUTUSAN-1433), penilaian penyusun |
| US-1920 baru | M | 12 | Satu endpoint T1 dengan dua transisi dalam satu transaksi, perluasan tabel pelaku dan kode alasan, test negatif (status, alokasi, kiriman ganda, rebutan, isolasi), tombol + dialog + isian ulang wizard, E2E |
| Watermark | — | 2 | Satu elemen kerangka + pemeriksaan kontras; penilaian penyusun (di bawah kelas S) |
| **Total tambahan** | | **±77** (58–96) | Di atas ±937 CR-047. Beranda dasbor (§6.8) tidak termasuk. Dampak ke gerbang 2027-01-15 dan target antara 2026-12-15 dihitung orkestrator dengan laju terukur (pola CR-047 §10) |

---

## 10. Paket kerja

Pola paket Tahap 8: 2–3 bagian per paket, satu putaran review, satu commit per paket. Urutan mengikuti "satu story tuntas" (story selesai beserta E2E sebelum pindah) dan U-2 (sesudah US-1909, sebelum US-1910).

| Paket | Bagian | Tingkat | Bergantung | Jam-task |
| --- | --- | --- | --- | --- |
| **P1** US-1918 backend | (a) migrasi `corporate_participant` + test katalog tabel; (b) endpoint daftar/tambah/detail/ubah/hapus, validasi bersama `participant-import`/`profile_rules`, audit, harness isolasi; (c) OpenAPI, registry kode, DD A20 | T1 (isolasi tenant, data pribadi; code-reviewer + DBA untuk migrasi) | US-1909 selesai | 12 |
| **P2** US-1918 web | (a) menu Peserta aktif, `/peserta` daftar/cari/filter/halaman, ditambah watermark di kerangka (KEPUTUSAN-1436); (b) tambah, detail (E-05), ubah, hapus dengan dialog; (c) E2E peserta (isolasi 404, ganda, hapus) + brief KR-33–KR-35 + salin audit/mockup ke `docs/design/` | T1 (data pribadi di BFF dan layar) | P1 | 9 + 2 |
| **P3** US-1919 grup | (a) migrasi grup + keanggotaan (FK komposit tenant); (b) endpoint grup dan anggota, filter grup di daftar peserta; (c) halaman grup + E2E | T1 (isolasi tenant) | P1, P2 | 12 |
| **P4** US-1906 wizard | (a) tabel snapshot + pratinjau + perubahan ringkasan/konfirmasi (sidik himpunan peserta, snapshot di transaksi konfirmasi); (b) wizard 4 langkah, "Buat pesanan", katalog ke langkah 2, tab peserta di detail pesanan, KR-24; (c) revisi E2E PS-1..PS-5 + pratinjau, grup lintas perusahaan, perubahan anggota di tengah wizard | T1 (harga dan pesanan, data pribadi; code-reviewer + DBA) | P3 (Q51-1 dan Q51-3 sudah dijawab) | 21 |
| **P5** US-1907 ke master | (a) endpoint impor slice 2 ke `corporate_participant` + grup tujuan (CSV) dengan pencocokan peserta tersimpan (KEPUTUSAN-1433); (b) halaman `/peserta/impor` (KR-30–KR-32) + E2E | T1 (impor data peserta) | P3; XLSX tetap menunggu pilihan pustaka KEPUTUSAN-720 | 9 (selisih) + sisa rencana US-1907 |
| **P6** US-1920 pembatalan | (a) endpoint batal: transisi pesanan + invoice satu transaksi, perluasan `actor_may`/`CancelReason`, migrasi CHECK kode alasan bila perlu, test negatif; (b) tombol + dialog di detail pesanan, isian ulang wizard, E2E (batal, status lain ditolak, isolasi, kiriman ganda) | T1 (penagihan; code-reviewer + DBA bila ada migrasi) | P4 | 12 |

Catatan:
- P2 dan P3 dapat berjalan paralel sesudah P1 bila memakai worktree terpisah tanpa berkas bersama; bila tidak, berurutan.
- P4 tidak bergantung pada P5: grup dapat diisi lewat formulir tambah peserta dan anggota grup.
- Production tetap tertutup untuk data peserta nyata (G-26).

---

## 11. Dampak ke scope, waktu, dan arsitektur (format templat CR)

- **Scope:** bertambah tiga story Must (US-1918, US-1919, US-1920); US-1906 dan US-1907 berubah; watermark di kerangka web korporat; non-scope di §3. Beranda dasbor (§6.8) diputuskan terpisah.
- **Waktu:** ±77 jam-task tambahan (§9). Urutan: sesudah US-1909, sebelum US-1910 (U-2).
- **Arsitektur:** tidak ada ADR baru. ADR-028 tetap; tafsiran butir 5 (NIK) dijaga dengan menonaktifkan NIK (K-2). Kelas `corporate_order_participant` berubah T → MS di DD A20 (K-3), di dalam pola ADR-013 butir 5.
- **Keputusan:** Diterima user 2026-12-07 (Telegram), masuk Fase 1.
