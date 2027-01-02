# ADR-034: Format respons API (`metadata` + `data`, `rc` 4 digit)

Status: Diterima (2026-12-01, KEPUTUSAN-678; diubah KEPUTUSAN-735 dan KEPUTUSAN-739 `[USER]`)
Tanggal: 2026-12-01
Tingkat ketelitian: T1 (menyentuh penegak otorisasi, autentikasi, dan BFF)
Mengganti: ADR-023 dan `docs/05-response-codes.md` untuk **seluruh** API, langsung di jalur yang ada (tanpa versi baru). ADR-023 menjadi "Digantikan" saat langkah kode selesai dan digabung.

## Konteks

User menetapkan satu format respons untuk semua API (`docs/API-STANDARD.md`). Format lama (ADR-023) sudah dipakai 82 endpoint, web backoffice, web korporat, situs, dan paket mobile developer. Jalur API sudah berversi (`/patient/v1`, `/backoffice/v1`, `/v1/corporate`, `/v1/public`).

## Keputusan

1. Aturan format, isi, dan test mengikuti `docs/API-STANDARD.md`. Penyimpangan hanya yang tertulis di ADR ini.
2. **Tanpa versi baru** (KEPUTUSAN-735, menggantikan rekomendasi `/v2` pada KEPUTUSAN-678). Format diganti di jalur yang ada; segmen `v1` di URL tetap, hanya isi responsnya berubah. `/health/*` ikut berubah, karena alasan mengecualikannya (tidak berversi) sudah tidak berlaku dan aturannya "every response". Semua konsumen di repo (BFF dan web) berubah di rangkaian yang sama, sehingga tidak ada keadaan setengah jadi yang dirilis.
3. **Daftar.** Daftar ditulis `data.items`. Tujuh daftar berpaginasi memakai kursor: `data: { items, next_cursor, has_more }`, tanpa `page`, `per_page`, dan `total`, karena itu butuh mengubah query. Daftar tanpa paginasi hanya memuat `items`. Daftar kosong memuat `items: []`.
4. **Galat.** Media type `application/json`. `type` dan `instance` (RFC 9457) dihapus. `correlation_id` tidak masuk isi; pelacakan lewat header `X-Correlation-Id`, yang sudah dikirim di setiap respons. `metadata.errors[]` memuat `field`, `message`, dan `code` (tambahan: layar keluhan backoffice memakainya).
5. **Berkas.** Sukses ekspor CSV Audit Log, gambar konten publik, dan PDF invoice B2B HR (`GET /v1/corporate/invoices/{b2b_invoice_id}/document`, CR-047 Paket 5b, KEPUTUSAN-1370, pengecualian disetujui `[USER]` terminal 2026-12-06, KEPUTUSAN-1376) tetap berupa berkas; galatnya memakai format baru.
6. **Bahasa.** `metadata.message` berbahasa Indonesia, sama untuk setiap kemunculan kode.
7. **405** tetap dijawab 404 (KU-03).
8. **Kode `rc`** adalah daftar di bawah, didefinisikan satu kali sebagai konstanta. Satu kode tidak dipakai untuk arti berbeda. Kode 409 tetap terpisah per kasus, karena layar web memilih teks dari kode.

| `rc` | Arti | Kode `/v1` |
| --- | --- | --- |
| `0000` | Berhasil | `2000000`, `2010000`, `2020000` |
| `1001` | Data tidak valid | `4220001` |
| `1003` | Permintaan tidak dapat dibaca | `4000001` |
| `1004` baru | Jenis berkas tidak didukung | `4150001` |
| `1005` baru | Permintaan atau berkas terlalu besar | `4130001` |
| `1006` baru | Terlalu banyak permintaan | `4290001` |
| `2001` | Belum login atau sesi berakhir | `4010001` |
| `2003` | Tidak diizinkan | `4030001` |
| `2004` baru | Akun nonaktif | `4010002` |
| `2007` baru | Aktivasi akun belum selesai (realm `korporat`, KEPUTUSAN-855) | `4010003` |
| `2008` baru | Autentikasi ulang diperlukan (A32-T13b, KEPUTUSAN-910) | `4010004` |
| `2009` baru | Notifikasi payment gateway tidak dapat diverifikasi (CR-057 Paket 2, ADR-033 butir 6) | `4010005` |
| `2005` baru | Permintaan tidak dapat diverifikasi (CSRF) | `4030101` |
| `2006` baru | Akun belum diizinkan mengelola master jenis layanan | `4030501` |
| `3001` | Data tidak ditemukan (juga objek terlarang dan 405, KU-03) | `4040001` |
| `3005` baru | Konflik status | `4090001` |
| `3006` baru | Kunci idempotensi dipakai dengan isi berbeda | `4090002` |
| `3101`–`3106` baru | Akun dan HR, urutan sama | `4090101`–`4090106` |
| `3110`–`3116` baru | Registrasi dan dokumen korporat, urutan sama | `4090110`–`4090116` |
| `3117`–`3120` baru | Pemulihan akses HR korporat (A32-T13b), urutan sama | `4090117`–`4090120` |
| `3121`–`3125` baru | Pesanan dan invoice korporat (CR-047 Paket 3, 5a, dan 5b): peserta melebihi maksimal, tarif pajak belum diatur, ringkasan berubah, penagihan korporat belum aktif, invoice pengganti untuk perusahaan yang sudah dihapus; urutan sama | `4090121`–`4090125` |
| `3126`–`3127` baru | Peserta perusahaan (CR-051 P1, US-1918): data sama dengan peserta lain di perusahaan yang sama, data peserta sudah diubah (versi berbeda); urutan sama | `4090126`–`4090127` |
| `3128`–`3129` baru | Grup peserta perusahaan (CR-051 P3, US-1919): nama grup sama dengan grup lain di perusahaan yang sama, grup sudah diubah (versi berbeda); urutan sama | `4090128`–`4090129` |
| `3130` baru | Tautan ubah email pasien tidak berlaku (F1-T57, US-105 AC4c): kedaluwarsa, dipakai, digantikan, milik akun lain, atau berbentuk salah | `4090130` |
| `3131` baru | Pesanan korporat (CR-051 P4, US-1906 AC4): daftar peserta (gabungan anggota grup terpilih atau semua peserta) berubah sejak pratinjau atau ringkasan | `4090131` |
| `3132` baru | Impor peserta korporat (CR-051 P5, US-1907): hasil per baris berubah sejak pratinjau impor (berkas, grup tujuan, peserta tersimpan yang cocok, atau anggota grup) | `4090132` |
| `3133` baru | Pembatalan pesanan korporat oleh HR (CR-051 P6, US-1920 AC4): invoice berlaku pesanan sudah punya alokasi pembayaran, termasuk sebagian | `4090133` |
| `3134` baru | Super Admin HR (CR-054 P2): Super Admin HR aktif terakhir perusahaan tidak dapat diturunkan atau dinonaktifkan | `4090134` |
| `3135` baru | Pengajuan perubahan data legal perusahaan (CR-054 P2 Bagian B): masih ada pengajuan yang menunggu pemeriksaan | `4090135` |
| `3136` baru | Undangan peserta korporat (US-1908): token undangan tidak berlaku (bentuk salah, tidak dikenal, final, kedaluwarsa, atau pesanan tidak memenuhi syarat), dijawab seragam | `4090136` |
| `3137` baru | Undangan peserta korporat (US-1908): email terverifikasi akun pasien berbeda dari email undangan | `4090137` |
| `3138` baru | Undangan peserta korporat (US-1908): batas kirim ulang undangan per peserta atau per perusahaan per hari tercapai | `4290138` |
| `3139` baru | Undangan peserta korporat (US-1908): undangan peserta tidak dapat dikirim ulang saat ini | `4090139` |
| `3140`–`3147` baru | Mutasi bank dan pelunasan (US-1910): mutasi sudah tercatat, alokasi melebihi sisa mutasi, alokasi melebihi sisa tagihan, invoice tidak menerima pembayaran, pembalik alokasi ditolak (pesanan sudah terjadwal), mutasi masih punya alokasi, lintas perusahaan belum dikonfirmasi, pemisahan tugas (penyetuju = pencatat); urutan sama | `4090140`–`4090147` |
| `3148`–`3149` baru | Atur ulang verifikasi WhatsApp pasien (US-207 AC5): tautan konfirmasi tidak berlaku (tidak dikenal, digantikan, kedaluwarsa, sudah dipakai, atau akun tidak aktif); email akun berganti kurang dari 72 jam lalu; urutan sama | `4090148`–`4090149` |
| `3150`–`3153` baru | Pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3, US-1921): metode tidak tersedia untuk invoice, pembayaran belum dapat dibuat (gagal-tertutup, 409 karena bergantung data/konfigurasi), masih ada instruksi aktif, invoice tidak dapat dibayar; urutan sama | `4090150`–`4090153` |
| `3154` baru | Rekening settlement klinik (CR-057 Paket 1, US-1923 AC3): pemasuk rekening tidak dapat memutuskannya sendiri | `4090154` |
| `3155` baru | Pembayaran invoice korporat (CR-057 Paket 3, US-1921 AC9): biaya metode berubah sejak ditampilkan | `4090155` |
| `3156` baru | Penutupan manual pesanan korporat (CR-057 Paket 5B, US-1925 AC8): status pesanan tidak memungkinkan penutupan atau berubah sejak diajukan | `4090156` |
| `3157` baru | Penutupan manual pesanan korporat (CR-057 Paket 5B, US-1925 AC8): sudah ada pengajuan yang menunggu persetujuan | `4090157` |
| `3158` baru | Rekening settlement klinik (CR-057 Paket 1, DD A5.4): ID settlement sedang dipakai rekening Aktif klinik lain | `4090158` |
| `3160` baru | Pendaftaran tenaga kesehatan (US-202 AC4, KEPUTUSAN-1755): klinik penaung tidak ada atau tidak dapat dipilih, jawaban identik | `4090160` |
| `3161` baru | Unggah dokumen izin tenaga kesehatan (US-202 AC2, B2): dokumen sudah disetujui atau tenaga kesehatan sudah terverifikasi | `4090161` |
| `3170`–`3174` baru | Verifikasi tenaga kesehatan (US-203): konfirmasi afiliasi klinik belum dicatat, STR/SIP sudah berakhir, berkas STR/SIP belum lengkap, pengajuan sudah diputuskan, dokumen pengajuan berubah sejak dibuka; urutan sama | `4090170`–`4090174` |
| `3175` baru | Penjadwalan pesanan korporat (US-1911 AC2, AB-83): pesanan belum lunas | `4090175` |
| `3260` baru | Nomor faktur pajak klinik (US-1926 AC4, CR-057 Paket 4A): invoice sudah punya nomor faktur pajak berlaku | `4090260` |
| `3290`–`3291` baru | Kehadiran peserta pesanan korporat (US-1912, US-1917 AC4, KEPUTUSAN-1788): pesanan belum Terjadwal atau Selesai, pencatatan sebelum hari layanan; urutan sama | `4090290`–`4090291` |
| `3292`–`3293` baru | Ringkasan hasil peserta pesanan korporat (US-1914, KEPUTUSAN-1789): pesanan belum Terjadwal atau Selesai, pencatatan sebelum hari layanan; urutan sama | `4090292`–`4090293` |
| `3201`–`3206` baru | Verifikasi identitas, urutan sama | `4090201`–`4090206` |
| `3207`–`3209` baru | Pemesanan pendaftaran klinik/lab (US-402): identitas penerima layanan belum disetujui (gerbang US-107, TD-720), jadwal tidak lagi tersedia (KU-09), harga berubah (AB-15); urutan sama | `4090207`–`4090209` |
| `3210`–`3213` baru | Pembayaran pesanan pasien (US-802 slice 2, US-801 AC1/AC5): pesanan tidak dapat dibayar, metode tidak tersedia, total berubah, layanan belum dapat dipesan atau dibayar (pesan netral untuk tahap pesan dan bayar, TD-1080 butir 4); urutan sama | `4090210`–`4090213` |
| `3214` baru | Bukti pembayaran pesanan pasien (US-804 AC1): pesanan belum dibayar | `4090214` |
| `3216`–`3218` baru | Anggota keluarga (US-108, US-109): NIK sudah tercatat di akun yang sama, perubahan tanggal lahir memindahkan kelompok usia, batas jumlah anggota keluarga; urutan sama | `4090216`–`4090218` |
| `3219` baru | Hapus anggota keluarga (US-109 AC2, TD-734(a)): masih punya pesanan terjadwal yang sudah dibayar dan belum selesai | `4090219` |
| `3220`–`3222` baru | Gerbang persetujuan dan status pemrosesan pemesanan (US-104 AC4/AC5, US-1601 AC2, US-1603 AC6; TD-736, TD-708): versi teks persetujuan berlaku belum disetujui, persetujuan ditarik, pemrosesan dibatasi; urutan sama | `4090220`–`4090222` |
| `3223`–`3224` baru | Status pendaftaran klinik/lab dari sistem rekanan (US-404 AC4, US-1404 AC2, KEPUTUSAN-1825): check-in di luar tanggal jadwal, status pendaftaran tidak mengizinkan perubahan; urutan sama | `4090223`–`4090224` |
| `3225` baru | Hasil lab dari sistem lab rekanan (US-901): pendaftaran lab belum atau tidak lagi menerima hasil | `4090225` |
| `3226` baru | Pemesanan sesi konsultasi (US-304, ADR-038 butir 13, KEPUTUSAN-2294): pesanan konsultasi menunggu pembayaran dengan penahanan aktif sudah mencapai batas | `4090226` |
| `3227` baru | Pembatalan pendaftaran klinik/lab oleh pasien sebelum bayar (PRD §3.6, KEPUTUSAN-2240): instruksi pembayaran masih berlaku | `4090227` |
| `3228`–`3229` baru | Gerbang status pemrosesan untuk perubahan data pasien (US-1601 AC2, US-1603 AC6; TD-708): persetujuan ditarik, pemrosesan dibatasi; urutan sama | `4090228`–`4090229` |
| `3230`–`3231` baru | Pembatalan pendaftaran klinik/lab oleh pasien sesudah bayar (US-805, KEPUTUSAN-2681): nominal refund yang dikonfirmasi berbeda dari perhitungan server, jadwal sudah dimulai; urutan sama | `4090230`–`4090231` |
| `3232` baru | Pencatatan transfer manual refund oleh Keuangan (TD-1942, AB-35): refund sudah pernah dikirim ke payment gateway | `4090232` |
| `3233`–`3236` baru | Koreksi kewajiban rekanan (TD-2740, keputusan owner P1/P2 2026-12-28): kewajiban Selesai perlu pengajuan disetujui, pengajuan masih menunggu, pengaju memutuskan sendiri, kewajiban pengganti tidak diizinkan; urutan sama | `4090233`–`4090236` |
| `3237`–`3238` baru | Klaim refund pasien (US-807 AC1, AC2): pesanan tidak memenuhi syarat atau di luar batas pengajuan, pesanan sudah punya klaim; urutan sama | `4090237`–`4090238` |
| `3239`–`3240` baru | Membuka ruang sesi konsultasi oleh pasien (US-305 AC1/AC4, US-306 AC1/AC3; PRD §3.5): waktu mulai belum tiba, durasi sesi sudah habis; urutan sama | `4090239`–`4090240` |
| `3241`–`3242` baru | Keputusan klaim refund oleh admin Ruang Sehat (US-807 AC3, AC5; TD-2853, AB-33): pesanan sudah punya refund lain, keputusan di luar wewenang pemutus (eskalasi); urutan sama | `4090241`–`4090242` |
| `3501`–`3503` baru | Katalog layanan, urutan sama | `4090501`–`4090503` |
| `3504` baru | Ubah data pendaftaran rekanan (TD-656): data rekanan sudah diubah sejak dibuka | `4090504` |
| `3701` baru | Tiket tidak dapat dibuka kembali | `4091101` |
| `3702` baru | Penerusan tiket ke rekanan belum diaktifkan | `4031101` |
| `4001` | Layanan di belakang Ruang Sehat (pihak ketiga atau perantara) melewati batas waktu | `5040001` |
| `4002` | Layanan di belakang Ruang Sehat (pihak ketiga atau perantara) tidak merespons dengan benar | `5020001` |
| `9001` | Kesalahan pada sistem | `5000001` |
| `9003` baru | Layanan sedang tidak tersedia | `5030001` |

   Arti yang ditegaskan user (KEPUTUSAN-778 `[USER]`): `1003` permintaan tidak dapat dibaca, `1006` batas laju, `2001` mencakup token tidak sah dan kedaluwarsa (`2002` tidak dipakai), `9003` juga untuk galat database. `1005` untuk setiap 413, berkas maupun JSON (KEPUTUSAN-779 `[USER]`).

   Belum dipakai: `1002`, `2002`, `3002`, `3003`, `3004`, `4003`, `9002`, `9999`. Kode yang dipakai cabang lain yang belum digabung (pembayaran, notifikasi) ditambahkan saat migrasi modulnya.
9. **Pelaksanaan**: langkah kode dikerjakan **sekarang** (KEPUTUSAN-739 `[USER]`, mengganti syarat menunggu pajak, pembayaran, jurnal, dan email; cabang-cabang itu menyesuaikan diri saat digabung); satu modul per commit; tanpa deploy, push, dan migrasi database. Urutan: pembantu respons, penangkap panic, dan fallback di jalur yang ada; lalu platform, identity, profile, corporate, catalog, content, audit; lalu BFF dan web; lalu test.

## Alternatif yang ditolak

- Versi baru `/v2` di samping `/v1` (rekomendasi Claude): ditolak user, tidak perlu versi.
- Memetakan semua konflik ke `3002`: layar web kehilangan teks per kasus.
- Menambah `total`: mengubah query, dilarang instruksi user.

## Konsekuensi

- Tidak ada dua format hidup berdampingan, jadi konsumen lama langsung tidak cocok: web (diubah bersama), dan mobile developer yang sudah menerima kontrak lama. Mobile developer **harus diberi tahu sebelum** kontrak `docs-mobile` disegarkan; waktunya diputuskan user.
- Demo memakai versi lama sampai dibangun ulang. Deploy dan push tetap butuh perintah user.
- Perilaku yang sekarang dapat keluar tanpa isi (panic, tiga fallback) mendapat isi.
- Kontrak test `docs/05-response-codes.md` dan `openapi_respons` perlu diganti sesuai daftar `rc`, dengan pengetatan yang setara (tidak dilonggarkan).
