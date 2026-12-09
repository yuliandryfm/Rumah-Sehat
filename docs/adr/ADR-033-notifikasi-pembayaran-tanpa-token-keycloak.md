# ADR-033: Endpoint notifikasi pembayaran DOKU tanpa token Keycloak (amandemen ADR-012 butir 3)

Status: **Diterima** (2026-12-01, KEPUTUSAN-677, `[USER]` Telegram 2026-12-01 12:42 "A"): opsi A ditambah cek status wajib. Rute belum dibangun (slice 2, TD-126).
Mengubah: ADR-012 butir 3 (ditambah satu alasan publik, `PublicReason::PaymentGatewayNotification`).
Tidak mengubah: ADR-015 butir 5 (notifikasi diverifikasi, disimpan unik, lalu diproses job), ADR-014 (khusus Partner Integration API).
Catatan 2026-12-09 (CR-057, ADR-036 butir 7): rute yang sama juga dipakai untuk pembayaran invoice korporat. Tidak ada rute publik baru; job pemroses memilah notifikasi menurut referensi DOKU (awalan `KP-` ke tabel `b2b_payment_*`, selain itu ke pembayaran pasien). Syarat Lunas korporat sama: tanda tangan sah, cek status wajib (butir 10), nominal cocok.
Tanggal: 2026-12-01 (direvisi 2026-12-01 sesudah review keamanan)
Tingkat ketelitian: T1 (otorisasi, pembayaran)

## Ringkasan untuk user

Setelah pasien membayar, DOKU memberi kabar ke server kita, tetapi DOKU tidak punya akun login di Ruang Sehat, sehingga perlu satu pintu khusus yang bisa dihubungi dari internet. Pintu ini hanya menerima kabar yang bersegel rahasia DOKU (tanda tangan digital); kabar palsu ditolak, kabar yang sama tidak dihitung dua kali, dan pintu ini tidak menampilkan data apa pun. Sebelum pesanan dianggap lunas, server juga bertanya balik langsung ke DOKU, sehingga pasien dapat menunggu sekitar satu menit.

## Konteks

- Pembayaran dikonfirmasi dari notifikasi DOKU yang diverifikasi keasliannya (US-802, NFR-INT-04, ADR-015 butir 5) `[DOK: adr/ADR-015-pembayaran-ledger-refund.md]`.
- ADR-012 butir 3 membatasi endpoint tanpa login pada alasan yang tercantum. Notifikasi pembayaran belum termasuk, padahal TB-1 di threat model sudah memuatnya sebagai lalu lintas dari internet `[DOK: adr/ADR-012-otorisasi-dan-isolasi-data.md]`.
- DOKU mensyaratkan Notification URL dapat dijangkau dari internet publik, dan tidak dapat mengirim ke URL yang "protected with authentication", di balik VPN, atau di port tak lazim `[SRC-1127]`. Token Keycloak karena itu tidak dapat disyaratkan.
- DOKU mewajibkan merchant memverifikasi notifikasi `[SRC-1120]`. Tanda tangan non-SNAP adalah HMAC-SHA256 dengan Secret Key atas `Client-Id`, `Request-Id`, `Request-Timestamp`, path Notification URL, dan digest badan `[SRC-1122]`.
- Notifikasi dapat datang lebih dari sekali `[SRC-1120]`. Tanpa jawaban 2xx, DOKU mencoba lagi 3 kali: 30 menit, 6 jam, dan 12 jam dari percobaan awal `[SRC-1123]`.
- **Alamat IP sumber notifikasi DOKU: `[TIDAK DIKETAHUI]`.** Pencarian di teks lengkap kedua situs dokumentasi DOKU tidak menemukan daftarnya (dicatat di `sources.md`, "Pencarian tanpa hasil"). Fitur "Whitelist Domain" DOKU membatasi domain halaman Checkout, bukan pengirim notifikasi `[SRC-1128]`.
- Verifikasi dan penyimpanan idempoten sudah ada (slice 1, commit squash `820b9b1`) tanpa rute HTTP. Review keamanan T1 slice 1: awalnya TIDAK LULUS (B-1, B-2), review ulang LULUS DENGAN CATATAN; gerbang lanjutannya di TD-127 dan TD-129. Tujuh permintaan reviewer dimasukkan di bawah.

## Keputusan

**Opsi A** (KEPUTUSAN-677): satu rute `POST` dengan `Policy::Public(PublicReason::PaymentGatewayNotification)`, yang keasliannya ditentukan tanda tangan HMAC DOKU, dengan seluruh pengaman berikut. Alasan publik ini hanya untuk notifikasi payment gateway; rute lain butuh amandemen baru.

1. **Tanda tangan wajib.** Client-Id dan HMAC diperiksa atas byte badan asli sebelum JSON diurai, dengan pembandingan waktu konstan. Secret Key hanya dari OpenBao. Tanpa Secret Key, rute tidak dipasang; tidak ada mode lewati verifikasi. Sandbox dan production memakai Client-Id dan Secret Key berbeda. Verifikator sekarang hanya menerima satu kunci; sebelum production, rotasi harus punya masa transisi dua kunci atau jendela henti yang disetujui (TD-129).
2. **Path dan metode tetap.** Hanya `POST` di satu path persis. Path yang ditandatangani berasal dari konfigurasi, bukan dari permintaan. Query string, percent-encoding, dan path yang baru cocok setelah dinormalisasi ditolak. Header `Client-Id`, `Request-Id`, `Request-Timestamp`, atau `Signature` yang ganda ditolak. Caddy dan WAF tidak boleh mengubah badan.
3. **Badan kecil.** Maksimal 64 KiB (KEPUTUSAN-693), dibatasi di Caddy dan di aplikasi sebelum badan dibaca penuh, dengan batas waktu baca badan (pengirim lambat).
4. **Batas laju** dengan anggaran terpisah dari endpoint publik lain, diutamakan per sumber dan batas konkurensi. Anggaran global hanya pagar terakhir yang longgar, karena penyerang tanpa kunci dapat menghabiskannya sebelum HMAC diperiksa. Jawaban batas laju selalu non-2xx. Memakai `rate_limit.rs` dan IP klien dari proxy tepercaya (KEPUTUSAN-400/403). Angkanya ditetapkan di slice 2 dan dapat dikonfigurasi. Volume DOKU `[TIDAK DIKETAHUI]`, jadi angka awal tidak boleh ketat sampai menolak notifikasi sah.
5. **Anti-putar-ulang.** `Request-Id` unik di database, ditambah jendela kesegaran (KEPUTUSAN-696). Kiriman ulang yang sama dijawab 2xx tanpa efek kedua. Itu belum cukup untuk dana: **syarat tegas**, penerimaan dana unik per ID transaksi penyedia, dan job slice 4 tidak dibangun sebelum field itu dikonfirmasi DOKU (TD-125d).
6. **Jawaban seragam.** Semua kegagalan keaslian mendapat jawaban yang sama tanpa rincian. Kegagalan database dijawab 5xx supaya DOKU mencoba lagi. 2xx hanya setelah baris tersimpan (commit). Per kasus: HMAC sah tetapi isi tak terbaca = disimpan `unrecognized`, 2xx; konflik isi = 4xx, tidak disimpan; stempel usang atau rusak = 4xx, tidak disimpan. Dua kasus terakhir tertangkap rekonsiliasi.
7. **Dampak minimal.** Rute hanya menyimpan log notifikasi; tidak membaca atau mengembalikan data pasien atau pesanan. Dana diproses job, yang mencocokkan percobaan pembayaran dan nominal (PG-01, PG-02).
8. **Log.** Kegagalan keaslian masuk security log tanpa badan, tanda tangan, atau rahasia. Pencatatan penolakan batas laju sekali per jendela. **Alarm** wajib untuk lonjakan kegagalan tanda tangan, dan untuk setiap konflik isi atau isi tak terbaca ber-HMAC sah (`webhook_anomaly`, KEPUTUSAN-698).
9. **Daftar izin IP** bersifat lapisan tambahan di Caddy, hanya dipasang bila DOKU memberi daftar resmi tertulis beserta cara pemberitahuan perubahannya (TD-125, PT-36). Tidak pernah menggantikan tanda tangan.
10. **Cek status wajib sebelum lunas.** Pesanan baru dianggap lunas sesudah server menanyakan status dan nominal langsung ke DOKU lewat koneksi keluar `[SRC-1129]` dan hasilnya cocok dengan percobaan pembayaran. Notifikasi saja tidak pernah mengonfirmasi pesanan. DOKU meminta pengecekan sesudah 60 detik sejak pembayaran selesai `[SRC-1129]`. Perilaku saat pengecekan gagal atau DOKU tidak terjangkau `[TIDAK DIKETAHUI]`, dirancang sebelum job penerimaan dana dibangun; dalam keadaan apa pun pesanan tidak dianggap lunas tanpa konfirmasi. Batasnya: menutup notifikasi palsu, bukan penyalahgunaan API dengan Secret Key yang bocor.

## Alternatif yang ditolak

- **B. Menanyakan status ke DOKU berkala, tanpa endpoint masuk.** API Check Status tersedia dan dipanggil dengan `invoice_number` atau `Request-Id` `[SRC-1129]`. Tidak ada pintu publik baru, tetapi konfirmasi ke pasien tertunda: DOKU meminta pemanggilan setelah 60 detik sejak pembayaran selesai `[SRC-1129]`. Batas laju API itu `[TIDAK DIKETAHUI]`. Juga menyimpang dari ADR-015 butir 5. Layak sebagai pelengkap untuk notifikasi yang hilang, bukan pengganti.
- **C. Kanal SNAP dengan tanda tangan asimetris.** Halaman tanda tangan asimetris SNAP menyebut path Notification URL `[SRC-1130]`, tetapi tetap butuh rute publik, sehingga tidak menghapus kebutuhan amandemen. Apakah DOKU Checkout dapat mengirim notifikasi SNAP `[TIDAK DIKETAHUI]`.
- **D. Daftar izin IP saja, tanpa tanda tangan.** Daftar IP `[TIDAK DIKETAHUI]`, dan bertentangan dengan kewajiban verifikasi `[SRC-1120]`.
- **E. Token Keycloak, VPN, atau Basic Auth.** Tidak didukung DOKU `[SRC-1127]`.

## Konsekuensi

Positif:
- Pembayaran dapat dikonfirmasi otomatis, dengan daftar endpoint publik tetap eksplisit di kode dan ADR.
- Penyerang tanpa Secret Key tidak dapat membuat notifikasi yang diterima.

Negatif, dan mitigasinya:

| Risiko | Mitigasi | Sisa risiko |
| --- | --- | --- |
| Secret Key bocor: notifikasi palsu dapat dibuat | OpenBao, tipe `Sensitive`, rotasi; job mencocokkan percobaan dan nominal; cek status wajib (butir 10); rekonsiliasi harian (US-811 AC2) | Penyalahgunaan API DOKU dengan kunci yang bocor tetap mungkin |
| Banjir permintaan menghabiskan anggaran global sehingga DOKU ikut ditolak (PG-08) | Anggaran terpisah, anggaran global jauh di atas per sumber, WAF (ADR-019 butir 3), cek status (butir 10) | Konfirmasi tertunda; bila 3 percobaan ulang juga gagal, perlu cek status atau kirim ulang manual dari Back Office `[SRC-1123]` |
| Percobaan ulang lewat jendela kesegaran, bila `Request-Timestamp` lama dipertahankan | Jendela 13 jam melampaui percobaan terakhir 12 jam | Perilaku DOKU dan kirim ulang manual `[TIDAK DIKETAHUI]` (TD-125) |
| Badan diubah proxy sehingga tanda tangan gagal | Caddy meneruskan byte apa adanya; uji sandbox | Rendah |

Yang harus dijaga:
- Test negatif wajib di slice 2: tanpa atau salah tanda tangan, Client-Id asing, path lain, query, badan terlalu besar, usang, putar ulang, header ganda, percent-encoding, badan lambat, konflik isi, isi tak terbaca, batas laju, dan tidak ada data di jawaban.
- Review T1 (code-reviewer, security) untuk slice 2; threat model PG-01 diperbarui (mekanisme penyedia sekarang diketahui).
- Uji sandbox DOKU sebelum production (TD-125).

## Belum diputuskan

- Pertanyaan daftar IP sumber dan perilaku percobaan ulang ke konfirmasi tertulis DOKU (PT-36): diajukan, belum dijawab user. Tidak menahan slice 2.
- KEPUTUSAN-690–699 yang dirujuk dokumen ini (termasuk KEPUTUSAN-693, 696, 698) tidak ikut disetujui oleh KEPUTUSAN-677 dan tetap menunggu user. Persetujuan user atas satu nama trigger di KEPUTUSAN-699 hanya sebatas KEPUTUSAN-672.
