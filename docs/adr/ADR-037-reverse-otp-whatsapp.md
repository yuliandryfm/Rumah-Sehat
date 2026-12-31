# ADR-037: Verifikasi nomor WhatsApp dengan konsep *reverse OTP*: pengguna mengirim kode dari WhatsApp-nya ke nomor bisnis Ruang Sehat

Status: **Diusulkan** (2026-12-19, CR-062). Arah ditetapkan user `[USER]` Telegram 2026-12-19 10:08 UTC ("jadikan prioritas, kerjakan sekarang") atas konsep *reverse OTP* untuk verifikasi WhatsApp. Dokumen ini menunggu review T1 (keamanan, code-reviewer) dan persetujuan user atas butir yang ditandai "usulan". Nomor ADR sementara; orkestrator dapat menomori ulang.
Mengubah bila diterima: ADR-032 butir 3 (arah pesan: masuk, bukan keluar), butir 4 (penjaga demo diperluas ke adaptor simulator), butir 5 (parameter kode untuk mode reverse), butir 8 (event), butir 10 (cakupan pengecualian T4-Q1 kini mencakup isi pesan masuk); ADR-011 butir 3 dan 5 hanya pada cara faktor kedua dibuktikan (faktornya tetap "menguasai nomor WhatsApp terdaftar").
Tidak mengubah: struktur alur Keycloak ADR-032 butir 2 (eksekusi `rs-wa-otp-form`, nilai `amr` `wa_otp`, penjaga akun, kode pemulihan, direct grant), pemulihan lewat tiket (ADR-032 butir 7.3), aturan nomor dan normalisasi E.164 +62 (ADR-032 butir 6), ADR-026.
Tanggal: 2026-12-19
Tingkat ketelitian: T1 (autentikasi, sesi, dan MFA; konfigurasi realm Keycloak; `otp-relay`; `aturan-kerja.md` §1)

## Konteks

**Keputusan user.**
- Verifikasi OTP WhatsApp memakai konsep *reverse OTP*: layar masuk menampilkan kode sekali pakai yang pendek dan tombol "Kirim lewat WhatsApp" (tautan `wa.me` berisi pesan dengan kode); pengguna mengirim pesan itu dari WhatsApp-nya sendiri ke nomor bisnis Ruang Sehat; penyedia WhatsApp meneruskan pesan **masuk** ke server; server mencocokkan kode dan nomor pengirim dengan nomor terverifikasi akun; layar masuk lalu berlanjut `[USER]` Telegram 2026-12-19 10:08 UTC (instruksi orkestrator, CR-062).
- **Kode disembunyikan** `[USER]` Telegram 2026-12-19 10:18 UTC (diteruskan orkestrator): kode tidak ditampilkan di layar masuk agar tidak mudah dibaca atau ditangkap; pengguna cukup menekan "Kirim lewat WhatsApp" yang membuka WhatsApp dengan pesan sudah terisi.
- **Verifikasi nomor** `[USER]` Telegram 2026-12-19 10:18 UTC: nomor pengirim pesan WhatsApp wajib sama dengan nomor yang terdaftar di sistem untuk akun itu; tidak sama = gagal, tanpa membocorkan bagian mana yang salah.
- Penyedia WhatsApp: user berlangganan layanan pihak ketiga, namanya belum diberikan `[TIDAK DIKETAHUI]`. Nomor bisnis Ruang Sehat `[TIDAK DIKETAHUI]`.
- Kode masuk WhatsApp berlaku untuk semua pengguna `[USER]` KEPUTUSAN-651; untuk pasien hanya saat registrasi dan login perangkat baru atau sesudah logout `[USER]` KEPUTUSAN-895.

**Keadaan sekarang** `[DOK: infra/keycloak/realms/korporat.json, pasien.json; crates/otp-relay; infra/keycloak/providers/rs-wa-otp]`.
- `rs-wa-otp-form` dan `rs-wa-enroll` dipakai realm `korporat` dan `pasien` (relay `REALMS` dan `WaRealm.SERVED` = `korporat`, `pasien`). Realm `nakes` belum punya berkas realm di repo.
- `otp-relay` hanya punya adaptor `static` (kode tetap demo). Adaptor `whatsapp` keluar (A32-T10) belum ada. Relay tidak dapat start di `DEPLOY_ENV=production` (penjaga lapis 1, ADR-032 butir 4).
- Status batas laju dan idempotensi relay ada di memori per host; dipindah ke penyimpanan bersama sebelum production (TD-159, KEPUTUSAN-758).

**Fakta eksternal (dibuka 2026-12-19; usulan entri `docs/sources.md` di bagian akhir).**
- Click to chat WhatsApp: "Use https://wa.me/<number> where the <number> is a full phone number in international format", "Omit any zeroes, brackets, or dashes when adding the phone number in international format", dan pesan terisi dengan "https://wa.me/whatsappphonenumber?text=urlencodedtext", di mana "urlencodedtext is the URL-encoded pre-filled message" `[SRC-1975, usulan]`.
- Webhook Meta: tanda tangan di header `X-Hub-Signature-256` yang diawali `sha256=`, dibuat dengan "a SHA256 signature using the payload and your app's App Secret"; validasi "You don't have to validate the payload, but you should"; pengiriman gagal dicoba ulang "over the next 36 hours", dan "Your server should handle deduplication in these cases" `[SRC-1976, usulan]`.
- Payload pesan masuk Cloud API: `messages[].from`, `messages[].id`, `messages[].timestamp`, `messages[].text.body`, `contacts[].wa_id`. **Nomor pengirim dapat tidak ada** (halaman "Business-scoped user IDs"): bila pengguna mengaktifkan fitur nama pengguna, "their phone number will not be included in webhooks, unless you have interacted with the user before", dan "Because you cannot control whether your users adopt usernames, you must support BSUID to avoid losing the ability to process their messages" `[SRC-1977, usulan]`. Ini risiko utama konsep ini (butir 9, R-1).
- Penyedia pihak ketiga (BSP) dibangun di atas Cloud API karena nomor bisnis hanya dapat didaftarkan untuk Cloud API sejak 1 Juli 2024 `[SRC-55]`. Apakah BSP meneruskan payload Meta apa adanya atau dengan bentuk sendiri, cara tanda tangan, dan apakah ia meneruskan `from` atau BSUID `[TIDAK DIKETAHUI]`.
- Isi pesan WhatsApp Cloud API diproses di pusat data Meta, termasuk di luar Indonesia selama diproses hingga 60 menit `[SRC-54]` `[SRC-997]`.

## Keputusan

### 1. Yang dibuktikan dan yang tidak berubah

- Faktor kedua tetap **kepemilikan nomor WhatsApp terverifikasi** (`rs_wa_phone`). Bedanya hanya arah: server tidak mengirim rahasia; pengguna membuktikan kepemilikan dengan mengirim pesan **dari** nomor itu. Kode di layar **bukan rahasia** (tampil di browser); ia hanya penanda yang mengikat pesan masuk ke satu tantangan di satu sesi autentikasi.
- Keamanan bertumpu pada: (a) nomor pengirim yang dilaporkan penyedia adalah nomor yang benar-benar mengirim (dijamin Meta, bukan oleh kita; simulator tidak memberi jaminan ini, butir 7); (b) keaslian webhook (tanda tangan dan jendela replay, butir 8); (c) pengikatan kode ke tantangan, sesi, akun, realm, dan tujuan; (d) umur pendek dan sekali pakai.
- Tidak berubah: eksekusi `rs-wa-otp-form` di alur yang sama, nilai referensi `amr` `wa_otp`, kategori brute force `otp`, penjaga akun, kode pemulihan sebagai ALTERNATIVE, direct grant ditolak, pemulihan lewat tiket.

### 2. Alur per realm (`korporat` dan `pasien`; `nakes` dan realm lain saat realmnya memakai `rs-wa-otp-form`)

| Alur | Eksekusi | Nomor yang wajib menjadi pengirim | Tujuan (`purpose`) |
| --- | --- | --- | --- |
| Login browser | `rs-wa-otp-form` sesudah password (KEPUTUSAN-873 faktor bawaan tetap) | `rs_wa_phone` terverifikasi | `login` |
| Atur ulang password | `rs-wa-otp-form` `purpose=reset` sesudah penjaga mode `reset` | `rs_wa_phone` terverifikasi | `reset` |
| Pendaftaran nomor (aktivasi, pemulihan lewat tautan) | `rs-wa-enroll` | nomor yang sedang didaftarkan (`rs_wa_phone_pending` atau ketikan HR di sesi tautan) | `enroll` |

Langkah (semua alur):
1. Keycloak meminta tantangan reverse ke relay: realm, ID pengguna, nomor yang wajib menjadi pengirim (bentuk simpan E.164), `purpose`, dan hash SHA-256 rahasia pengikat sesi (butir 4).
2. Relay membangkitkan kode, menyimpan tantangan, dan menjawab `challenge_id`, kode, teks pesan, sisa umur, petunjuk 4 digit terakhir, dan mode masuk (`simulator` atau `provider`).
3. Halaman **tidak menampilkan kode** `[USER]`. Halaman menampilkan petunjuk "kirim dari WhatsApp dengan nomor berakhiran 1234", tombol "Kirim lewat WhatsApp" (tautan `wa.me` ke nomor bisnis dengan teks terisi; kode hanya ada di atribut `href` tautan, butir 3a), tombol "Saya sudah mengirim", dan "Buat kode baru". Halaman memeriksa status otomatis tiap 5 detik selama halaman terlihat (kiriman formulir yang sama, tanpa endpoint baru di Keycloak).
4. Penyedia meneruskan pesan masuk; relay mencocokkan (butir 5) dan menandai tantangan terverifikasi.
5. Pemeriksaan status berikutnya: relay menjawab `verified` sekali (lalu tantangan dihapus) beserta bukti MAC; Keycloak memeriksa bukti dan memanggil `success()`.

Pendaftaran nomor (`rs-wa-enroll`) mengikuti langkah yang sama dengan penerima `enroll`. Sesudah verifikasi, `rs_wa_phone` ditulis seperti sekarang. Nomor yang belum terverifikasi tetap hanya dapat menjadi pengirim yang diharapkan untuk `enroll` (invarian ADR-032 butir 6.1).

### 3. Kode dan teks pesan

| Parameter | Nilai | Dasar |
| --- | --- | --- |
| Bentuk | `RS-` + 10 karakter dari 31 simbol (angka 2–9 dan A–Z tanpa I, L, O), CSPRNG OS, *rejection sampling* | Alfabet ADR-032 butir 5; kode tidak diketik pengguna (tersembunyi, terisi di pesan), jadi panjang tidak membebani; awalan `RS-` membuat token mudah dikenali di pesan |
| Keunikan | Unik di antara tantangan aktif seluruh relay (dibangkitkan ulang bila bentrok, paling banyak 8 kali, lalu gagal sementara) | Pesan masuk dicari berdasarkan kode |
| Entropi | 31^10 ≈ 2^49,5. Keamanan tetap bertumpu pada nomor pengirim (butir 5); entropi menjaga agar token tidak dapat ditebak pengirim lain (yang paling banyak hanya dapat menutup tantangan orang lain) dan agar token yang tidak tampil tidak dapat direkonstruksi | ASVS 6.5.4 ≥ 20 bit `[SRC-992]` |
| Umur | 5 menit | ≤ 10 menit (ADR-032 butir 5) |
| Sekali pakai | Status `verified` dikembalikan tepat sekali; tantangan lalu dihapus | ASVS 6.5.1 |
| Teks pesan (usulan, menunggu persetujuan user) | Login: "Kode verifikasi Ruang Sehat: RS-XXXXXXXXXX. Saya sendiri yang sedang masuk ke {nama realm}. Jangan kirim pesan ini atas permintaan orang lain." Reset: "...sedang mengatur ulang password...". Enroll: "...sedang mendaftarkan nomor WhatsApp ini...". `{nama realm}` = "Ruang Sehat Korporat" atau "aplikasi Ruang Sehat" | Frasa konteks dan peringatan melawan phishing (butir 6). Teks final `[TIDAK DIKETAHUI]` |
| Pencocokan teks | Hanya token `RS-` + 10 simbol, huruf besar-kecil bebas, spasi di sekitar diabaikan. Pesan dengan nol atau lebih dari satu token diabaikan. Frasa konteks tidak wajib (pengguna dapat mengubah teks) | Pesan paling banyak 1024 byte; sisanya tidak diproses |

### 3a. Kode tersembunyi: yang tetap dapat terlihat dan mitigasinya `[USER]`

- Halaman tidak memuat kode sebagai teks yang terlihat. Kode hanya ada di nilai `href` tombol "Kirim lewat WhatsApp" (`https://wa.me/<nomor bisnis>?text=<pesan ter-URL-encode>` `[SRC-1975, usulan]`), dengan `rel="noopener noreferrer"` dan `referrerpolicy="no-referrer"`. Catatan sesi Keycloak menyimpan kode (memori, tidak dipersistenkan) supaya halaman yang dimuat ulang tetap dapat membuat tautan yang sama.
- Yang tetap dapat terlihat, dan mengapa sisa risikonya kecil:

| Tempat | Siapa yang dapat melihat | Mitigasi |
| --- | --- | --- |
| Atribut `href` di DOM (alat pengembang, pratinjau tautan di bilah status saat kursor di atas tombol) | Pengguna perangkat itu sendiri, atau orang yang melihat layarnya | Kode tidak dicetak sebagai teks; umur 5 menit; mengirim dari nomor lain tidak berhasil dan justru menutup tantangan (butir 5) |
| Riwayat browser dan pengalihan `wa.me` ke `api.whatsapp.com` | Pengguna perangkat; Meta (sama dengan isi pesan) | Kode sekali pakai, kedaluwarsa 5 menit; tanpa nilai sesudah dipakai |
| Isi pesan di WhatsApp pengguna dan ponsel tujuan | Pemilik ponsel; operator nomor bisnis (BSP) | Sesudah terverifikasi kode hangus; BSP terikat kontrak (ADR-032 butir 10) |
| Kode QR untuk pengguna desktop (bila dibuat) | Siapa pun yang dapat memotret layar | QR hanya tampil setelah pengguna menekan "Tampilkan QR"; pemindai dari nomor lain gagal (pengirim wajib nomor terdaftar) |

- Batas jujur: menyembunyikan kode **tidak** menghentikan serangan *relay*/phishing (penyerang cukup meneruskan tautan atau mengirim ulang teksnya ke korban). Perlindungan utamanya tetap pencocokan nomor pengirim, teks konteks di pesan, dan umur pendek (butir 6).
- Alternatif yang lebih tertutup (tidak dipilih sekarang): tombol berupa kiriman formulir ke Keycloak yang menjawab pengalihan 303 ke `wa.me`, sehingga kode tidak ada di HTML sama sekali (masih di riwayat dan pengalihan). Perilaku `session_code` Keycloak saat tab kedua memakai jawaban pengalihan `[TIDAK DIKETAHUI]`, perlu diuji `keycloak-check` dulu.
- Panel simulator demo tidak menampilkan kode: penguji memilih nomor pengirim dan Keycloak menyusun teks pesan dari catatan sesi; isian "teks lain" opsional hanya untuk uji negatif.

### 4. Pengikatan ke sesi autentikasi

- Keycloak membangkitkan rahasia pengikat 32 byte CSPRNG per tantangan dan hanya mengirim SHA-256-nya saat membuat tantangan. Rahasia disimpan di catatan sesi autentikasi (memori, tidak dipersistenkan, pola ADR-032 butir 1) bersama `challenge_id`.
- Pemeriksaan status wajib menyertakan `challenge_id` dan rahasia pengikat; salah satu salah = jawaban `closed` yang sama dengan tantangan tidak ada (tanpa membedakan).
- Bukti `verified`: `HMAC-SHA256(K_host, frame)` memakai bingkai MAC yang sama dengan ADR-032 butir 3 (salt acak per tantangan, `challenge_id`, realm, `account_ref`, `purpose`, nomor) dengan bidang kode diisi `rv1:` + kode. Awalan `rv1:` memisahkan domain dari MAC mode keluar (kode 6 byte). Keycloak memeriksa bukti dengan kuncinya sendiri; jawaban `verified` tanpa bukti sah dianggap gagal.
- Satu tantangan aktif per (realm, akun): tantangan baru menutup yang lama. Satu tantangan per sesi autentikasi: "Buat kode baru" menutup yang lama di relay sebelum yang baru tampil.

### 5. Aturan pencocokan pesan masuk

1. Pesan dari adaptor masuk (butir 7, 8) dinormalkan menjadi: nomor pengirim (E.164 +62 lewat fungsi normalisasi bersama `phone-id`, atau tidak ada), teks, ID pesan penyedia, waktu terima.
2. Duplikat ID pesan penyedia dalam 37 jam diabaikan (idempotensi; Meta mencoba ulang hingga 36 jam `[SRC-1976]`). ID pesan dicatat "sudah diproses" hanya sesudah lolos batas laju (butir 9); pesan yang ditolak batas laju tidak dicatat, sehingga coba ulang penyedia untuk ID yang sama dinilai lagi, bukan dibuang sebagai duplikat (TD-774).
3. Tanpa nomor pengirim (pengguna bernama pengguna, R-1), nomor bukan +62, atau tanpa tepat satu token kode: diabaikan, dihitung di security log sebagai kelas.
4. Token dicari di tantangan aktif. Tidak ada atau kedaluwarsa: diabaikan.
5. Nomor pengirim **sama persis** `[USER]` 2026-12-19 10:18 (bentuk simpan E.164) dengan nomor yang diharapkan tantangan: tantangan menjadi `verified`.
6. Nomor pengirim berbeda: tantangan **ditutup** (alasan internal `mismatch`). Kode yang sudah sampai ke WhatsApp pihak lain dianggap bocor. Keycloak mencatat kegagalan (`failureChallenge`, dihitung deteksi brute force) dan halaman menampilkan pesan seragam "Kode tidak berlaku lagi. Buat kode baru dan kirim dari nomor WhatsApp yang berakhiran 1234." Halaman **tidak** menyebut apakah penyebabnya pengirim salah, kedaluwarsa, atau diganti tantangan lain.
7. Relay tidak membalas pesan ke pengirim (tidak ada pesan keluar di mode reverse).

### 6. Ancaman dan mitigasi

| Ancaman | Mitigasi | Sisa |
| --- | --- | --- |
| Pemalsuan nomor pengirim | Nomor pengirim hanya dipercaya dari webhook penyedia yang tanda tangannya sah dan dalam jendela replay (butir 8). Simulator hanya di `local`/`staging` dan ditolak dua lapis di production (butir 7) | Bergantung pada Meta dan BSP; kompromi akun BSP atau kebocoran rahasia webhook = pemalsuan pengirim. Rahasia webhook di OpenBao, diputar |
| Orang lain mengirim kode (bukan pemilik nomor) | Wajib sama dengan nomor terverifikasi; beda nomor menutup tantangan | Orang yang memegang ponsel korban dalam keadaan terbuka tetap dapat mengirim: sama dengan OTP keluar (ia dapat membaca kode) |
| Phishing atau *relay attack*: penyerang memegang password, membuka login, lalu menyuruh korban mengirim kode ("verifikasi akun Anda, kirim pesan ini") | Teks pesan menyebut tujuan dan larangan mengirim atas permintaan orang lain; umur 5 menit; satu tantangan aktif per akun; layar menampilkan akhir nomor; tautan hanya dibuat di halaman Keycloak; edukasi dan SOP support "Ruang Sehat tidak pernah meminta Anda mengirim kode" | **Sisa terbesar konsep ini**: korban yang tertipu tetap dapat mengirim. Setara dengan korban OTP keluar yang membacakan kodenya. Usulan tambahan: pemberitahuan sesudah verifikasi ke email akun atau balasan WhatsApp (pertanyaan user Q3) |
| Penyerang mengirim pesan dengan kode tebakan dari nomornya sendiri | Pengirim harus nomor terverifikasi akun; tebakan dari nomor lain paling banyak menutup tantangan akun lain (penolakan layanan kecil); batas laju per pengirim (butir 9) | DoS: penyerang yang menebak kode aktif dapat memaksa korban membuat kode baru. Peluang per tebakan ≈ jumlah tantangan aktif / 2^49,5 |
| Tantangan sesi lain dipakai (pencampuran sesi) | `challenge_id` + rahasia pengikat di catatan sesi; status tanpa keduanya = `closed`; bukti MAC mengikat akun, realm, tujuan, nomor | - |
| Replay webhook atau pesan lama | Jendela waktu dan ID pesan penyedia (butir 8); tantangan sekali pakai | - |
| Banjir pesan masuk atau polling | Batas per pengirim, global, ukuran pesan, dan jumlah pemeriksaan per tantangan (butir 9) | Status di memori per host (TD-159) |
| Pengguna bernama pengguna WhatsApp (nomor disembunyikan) | Pesan tanpa nomor diabaikan; pengguna memakai kode pemulihan (bila ada) atau jalur lain | R-1, pertanyaan user Q1 |
| Kode atau nomor bocor di log | Kode, teks pesan, dan nomor lengkap tidak pernah dicatat di relay, Keycloak, audit, atau security log; hanya 4 digit terakhir di layar | - |

### 7. Port masuk dan adaptor `simulator` (khusus `local` dan `staging`)

- Port: sumber pesan masuk menghasilkan `InboundMessage { sender: Option<LoginPhone>, text, provider_message_id, received_at }`. Pemrosesan (butir 5) tidak tahu asal pesan.
- **Adaptor `simulator`:** `POST /otp/v1/simulator/inbound-messages` di relay (token pembawa yang sama, jaringan Docker khusus Keycloak dan relay), badan `{ "sender": "...", "text": "..." }`, ID pesan dibangkitkan relay. Dipanggil Keycloak dari panel "Simulator WhatsApp (khusus demo)" di halaman kode. Penguji mengetik nomor pengirim sendiri (nomor lengkap akun tidak pernah dikirim ke halaman).
- **Penjaga (perluasan ADR-032 butir 4, TD-159):**
  - lapis 1, relay: `OTP_INBOUND=simulator` hanya dapat dibuat dengan `DemoEnv` (tipe tanpa nilai production); `DEPLOY_ENV=production` tetap tidak dapat start dengan konfigurasi apa pun yang memuat simulator;
  - lapis 2, Keycloak: jawaban relay `inbound_mode=simulator` ditolak bila `deploy-env` bukan `local`/`staging` (kosong atau tak dikenal = production); panel simulator hanya dirender dan aksi `simulate` hanya diteruskan bila kedua syarat terpenuhi;
  - lapis 3, deploy: checklist production menolak `OTP_INBOUND=simulator`.

### 8. Kontrak adaptor penyedia nyata (dibangun sesudah penyedia diketahui)

| Butir | Isi | Yang wajib dipastikan dari dokumen penyedia |
| --- | --- | --- |
| Endpoint | Rute publik `POST /v1/webhooks/whatsapp/inbound` lewat Caddy. Diganti butir 8a (TD-785): listener kedua khusus webhook di proses relay, hanya dapat dijangkau lewat Caddy; API bertoken relay tetap tanpa port publik | IP sumber penyedia (allowlist opsional), metode verifikasi URL (misalnya *challenge* GET) |
| Keaslian | Tanda tangan atas badan mentah (misalnya HMAC-SHA256 dengan rahasia aplikasi di header `X-Hub-Signature-256` pada Meta `[SRC-1976, usulan]`), dibandingkan waktu konstan **sebelum** JSON diurai; badan maksimum 3 MiB (butir 8a; semula 64 KB) | Algoritme, header, rahasia, rotasi rahasia BSP |
| Replay | Tolak pesan dengan `timestamp` lebih tua dari umur kode (5 menit) atau lebih dari 60 detik di masa depan | Ada tidaknya `timestamp` per pesan dan zona waktunya |
| Idempotensi | ID pesan penyedia disimpan ≥ 36 jam (Meta mencoba ulang hingga 36 jam `[SRC-1976, usulan]`); duplikat dijawab 200 tanpa diproses | Bentuk ID pesan BSP |
| Nomor pengirim | `messages[].from` atau padanannya, dinormalkan ke E.164 +62. Pesan tanpa nomor (BSUID saja) diabaikan sampai keputusan Q1 | Apakah BSP meneruskan `from`/`wa_id` atau hanya BSUID |
| Jawaban | 200 cepat untuk semua pesan yang tanda tangannya sah (termasuk yang diabaikan), 401 untuk tanda tangan salah, tanpa memantulkan isi | Kebijakan coba ulang BSP |
| Penyimpanan bersama | Dua host Keycloak dan satu titik masuk webhook butuh penyimpanan tantangan bersama (bukan memori per host). Pilihan: tabel penyangga PostgreSQL instans (a) dengan hash kode dan nomor (append-only plus pembersihan, ADR-008), atau Valkey (menunggu konfirmasi gate). Ditetapkan di ADR terpisah bersama DBA (TD baru) | - |

### 8a. Webhook WhatsApp Cloud API: listener publik, rahasia, Caddy, dan penjaga production (TD-785; usulan teknis, menunggu review T1)

Menjabarkan butir 8 untuk penyedia yang sudah ditetapkan: WhatsApp Cloud API langsung dari Meta (KEPUTUSAN-1849 `[USER]`), nomor bisnis owner dipindah ke Cloud API (KEPUTUSAN-1855 `[USER]`). Baris "Endpoint" butir 8 (proses terpisah, bukan relay) diganti oleh usulan KEPUTUSAN-1864: karena tantangan disimpan di memori relay (TD-769), pesan masuk harus sampai ke proses relay yang memegang tantangan.

**Fakta Meta yang dipakai** (dibuka 2026-12-19; usulan entri `docs/sources.md` di laporan TD-785, nomor mulai SRC-1982):
- Verifikasi langganan: `GET` dengan `hub.mode=subscribe`, `hub.challenge`, `hub.verify_token`; verify token adalah "A verification string of your own choosing"; sah = "respond with HTTP status `200` and the `hub.challenge` value", tidak sah = status 400-an atau apa pun selain 200 `[SRC-1983, usulan]`.
- `POST` membawa `X-Hub-Signature-256: sha256=<hash>` yang "calculated using the post body payload and your app secret as the secret key"; endpoint wajib bersertifikat TLS sah, "Self-signed certificates are not supported" `[SRC-1983, usulan]`.
- "Webhook payloads can be up to 3 MB"; pengiriman gagal (status selain 200) dicoba ulang "for up to 7 days" dan dapat menghasilkan duplikat; sebagian webhook tidak dikirim bila aplikasi masih Dev mode; bidang `messages` "describes messages sent from a WhatsApp user to a business" dan butuh izin `whatsapp_business_messaging` `[SRC-1982, usulan]`.
- Webhook Graph API dikirim berkelompok "with a **maximum** of 1000 updates" `[SRC-1976]`.
- `messages[].from` tidak ada bila pengguna memakai nama pengguna dan nomornya tidak tersedia; `from_user_id` (BSUID) selalu ada; `value.metadata.phone_number_id` ada di setiap perubahan `[SRC-1985, usulan]` (melengkapi SRC-1977).
- App Secret dilihat dan di-reset di Basic Settings App Dashboard; "It is not possible to programmatically rotate the app secret" `[SRC-1984, usulan]`.

**Keputusan teknis (usulan):**

| Butir | Isi |
| --- | --- |
| Penempatan | Listener kedua di proses `rs-backend otp-relay` (`OTP_WEBHOOK_BIND`), HTTP biasa, di jaringan Docker khusus yang hanya dibagi relay dan Caddy (TLS diterminasi Caddy, ADR-025 butir 3). Listener ini memakai fungsi penanganan dan tipe terpisah dari listener HTTPS Keycloak; tidak ada jalur kode ke rute bertoken pembawa (`/otp/v1/*`). Diuji: rute relay dengan token pembawa sah tetap 404 di listener publik |
| Rute | Hanya `GET` dan `POST` persis `/v1/webhooks/whatsapp/inbound` (path butir 8). Path, metode, atau query lain pada `POST` = 404 tanpa membaca badan |
| URL publik | `https://<host webhook>/v1/webhooks/whatsapp/inbound`. Usulan: host khusus (misalnya subdomain `wa-webhook.` dari domain production) yang **hanya** berisi snippet ini dan `respond 404`, supaya rute lain tidak pernah dapat dijangkau dari host itu. Domain production `[TIDAK DIKETAHUI]` |
| Caddy | Snippet `infra/caddy/snippets/whatsapp-webhook.caddy`: matcher `method` + `path` persis; `POST` ditulis ulang ke path tetap tanpa query, `request_body max_size 3MiB` (Caddy menolak 413 langsung dari `Content-Length` atau saat badan dibaca melewati batas `[SRC-1988, usulan]`), dan `reverse_proxy` dengan `request_buffers 3MiB` (badan disangga penuh di Caddy sebelum diteruskan, sehingga pengirim lambat tidak menahan slot koneksi relay `[SRC-1989, usulan]`); `GET` ditulis ulang ke path tetap dengan query asli dipertahankan (rewrite tanpa `?` tidak mengubah query `[SRC-1987, usulan]`) dan tidak dicatat di log akses (`log_skip`, query memuat verify token `[SRC-1990, usulan]`). Caddy standar tidak punya batas laju `[SRC-1743]`, jadi batas laju ada di listener |
| Urutan `POST` di listener | (1) path dan metode, tanpa query (Caddy membuang query; query yang tetap sampai = 404); (2) `Content-Length` > 3 MiB = 413; (3) tepat satu header `X-Hub-Signature-256` berbentuk `sha256=` + 64 heksadesimal, selain itu 401 (2 dan 3 sebelum badan dibaca); (4) badan dibaca dengan batas 3 MiB (lebih = 413) dan tenggat baca badan 3 detik, lebih pendek dari batas koneksi (lewat = 408); (5) HMAC App Secret dibanding waktu konstan, salah = 401 dan hanya dihitung `unauthorized`; (6) batas laju 600 kiriman **bertanda tangan sah** per menit (sama dengan `GLOBAL_INBOUND_PER_MINUTE`), lebih = 429 + `Retry-After` (Meta mencoba ulang); (7) baru diurai. Kiriman tanpa tanda tangan sah tidak pernah memakai anggaran kiriman Meta (review T1 TD-785 BLOKIR-1a). Semua jawaban tanpa isi masukan |
| Ukuran badan | 3 MiB di relay dan Caddy (Meta: hingga 3 MB `[SRC-1982, usulan]`; satuan MB Meta tidak dijelaskan, jadi dipilih MiB yang lebih besar agar batch sah tidak ditolak lalu dicoba ulang 7 hari). Butir 8 lama (64 KB) diganti. Koneksi publik bersamaan paling banyak 16 (memori badan terburuk ±48 MiB), batas waktu header 5 detik, baca badan 3 detik, koneksi 10 detik |
| `GET` verifikasi | Batas laju 30/menit; `hub.mode=subscribe`, verify token dibanding waktu konstan, `hub.challenge` hanya angka ≤ 64 (KEPUTUSAN-1864); parameter ganda = gagal; sah = 200 `text/plain` berisi challenge, selain itu 403 |
| Satu butir rusak tidak menggugurkan batch | Payload diurai per butir: `messages[]` yang tidak sesuai bentuk (misalnya tanpa `id`, `meta.rs:113` lama menggugurkan seluruh payload) menjadi kelas `malformed` untuk butir itu saja; butir lain tetap diproses. `entry`/`changes` yang bukan bentuk yang dikenal dilewati per butir |
| Jawaban sesudah tanda tangan sah | Selalu 200 (termasuk butir yang diabaikan), supaya Meta tidak mencoba ulang pesan yang memang tidak akan diproses. Coba ulang Meta hingga 7 hari tidak membuka replay: pesan dengan `timestamp` lebih tua dari 5 menit selalu `stale`, sehingga deduplikasi 37 jam (KEPUTUSAN-1862) sudah melebihi jendela yang dapat memverifikasi |
| Rahasia | KV v2 OpenBao, entri `OTP_META_KV_PATH` (production diusulkan `secret/data/rs/otp-relay/meta-webhook`), field `app_secret` (dari Meta, tidak kosong, ≤ 256 byte) dan `verify_token` (kita bangkitkan: ≥ 32 karakter ASCII tampak; skrip memakai 64 heksadesimal CSPRNG). Dibaca relay saat start dengan identitas OpenBao relay yang sama dengan `bearer`/`mac_key`; policy `infra/openbao/policies/rs-otp-relay.hcl` (hanya `read` dua entri relay). Nilai tidak pernah dicetak; galat start hanya menyebut tahap (`meta_webhook`) |
| Rotasi | App Secret di-reset manual di App Dashboard `[SRC-1984, usulan]`; sesudah reset, tulis nilai baru ke KV lalu restart relay. Selama jeda, `POST` dijawab 401 dan Meta mencoba ulang; pesan yang tertunda > 5 menit menjadi `stale` (pengguna menekan "Buat kode baru"). Verify token hanya dipakai saat menyimpan Callback URL; rotasi = ganti di KV dan di dashboard |
| Penjaga production (lapis 1, relay) | `DEPLOY_ENV=production` hanya dapat start bila `OTP_INBOUND=meta_cloud_api` **dan** `OTP_SENDER=none` (jalur kode keluar mati, rute `/otp/v1/challenges` 404). Kode tetap (`OTP_STATIC_CODE*`), `OTP_SENDER` selain `none`, dan `OTP_INBOUND` selain `meta_cloud_api` (termasuk `simulator` dan kosong) = gagal start dengan nama variabel saja. `OTP_WEBHOOK_BIND` dan `OTP_META_KV_PATH` wajib bila `meta_cloud_api` dan ditolak bila tidak (listener publik tidak pernah terbuka tanpa sengaja). `meta_cloud_api` juga boleh di `local`/`staging` (nomor uji Meta) |
| Penjaga lapis 2 dan 3 | Keycloak tetap menolak `inbound_mode=simulator` di luar `local`/`staging`; mode Meta dijawab `provider`. Checklist deploy production (TD-159) ditambah: `OTP_INBOUND=meta_cloud_api`, `OTP_SENDER=none`, Keycloak `factor-mode=reverse` |
| Topologi production (gate) | Tantangan di memori per host (TD-769): webhook yang masuk lewat Caddy host A hanya mencapai relay host A. Sebelum production dengan dua host Keycloak aktif, TD-769 wajib selesai; sampai itu, mode Meta hanya sah dengan satu host Keycloak+relay aktif dan Caddy kedua host meneruskan webhook ke relay host itu |
| Log, kesehatan, peringatan | Kejadian sebelum tanda tangan sah hanya dihitung dan diringkas per menit: satu baris security log `mfa_reverse_webhook` per kelas (`unauthorized`, `too_large`, `rate_limited`, `not_found`, `body_timeout`, `subscribe_failed`) dan satu baris app log koneksi; `subscribe_ok` dicatat; per butir sah tetap `mfa_reverse_inbound` (sumber `provider`). Healthcheck kontainer memeriksa kedua port. Usulan aturan peringatan (agen dan aturan Loki belum ada, KEPUTUSAN-80): `unauthorized` > 20 per 10 menit (App Secret salah sesudah rotasi, atau pemindaian); ada `mfa_reverse_challenge issued` ≥ 5 dalam 15 menit tanpa satu pun `mfa_reverse_inbound` (langganan hilang, aplikasi kembali ke Dev mode, atau Caddy salah rute) |
| Lokasi data | Tidak berubah dari butir 11: isi pesan tidak disimpan; badan diproses di memori dan dibuang sesudah dijawab |

**Ancaman tambahan dan mitigasinya:**

| Ancaman | Mitigasi |
| --- | --- |
| Pemalsuan pesan masuk (pengirim palsu) | HMAC App Secret atas badan mentah sebelum diurai, waktu konstan; App Secret hanya di OpenBao dan memori relay |
| Banjir permintaan tanpa tanda tangan atau badan besar | 401 sebelum badan dibaca bila header tidak berbentuk benar; 413 dari `Content-Length` sebelum membaca; batas badan saat dibaca; tanda tangan salah = 401 tanpa memakai anggaran kiriman sah; 16 koneksi; tenggat header 5 detik dan baca badan 3 detik; Caddy membatasi badan dan menyangganya penuh lebih dulu. Biaya per kiriman palsu: paling banyak membaca 3 MiB dan satu HMAC, dibatasi jumlah koneksi |
| Penghabisan anggaran `POST` atau slot koneksi oleh pihak yang tahu URL | Anggaran hanya dipakai kiriman bertanda tangan sah (hanya Meta yang dapat membuatnya), jadi banjir tanda tangan palsu tidak membuat kiriman Meta 429 (diuji: 30 POST bertanda tangan salah, lalu kiriman sah tetap 200 dan tantangan terverifikasi). Badan lambat: disangga Caddy (`request_buffers`), dan relay melepas slot sesudah 3 detik (diuji: semua slot diisi badan lambat, semuanya 408, lalu kiriman sah 200). Sisa: banjir koneksi cepat dalam jumlah besar tetap dapat mengisi 16 slot sesaat; terdeteksi lewat peringatan `unauthorized`. Tindak lanjut (TD baru): mTLS webhook atau allowlist IP Meta `[SRC-1982, usulan]` di Caddy |
| Menebak verify token lewat `GET` | Token ≥ 32 karakter acak, dibanding waktu konstan, batas 30 `GET`/menit, kegagalan dihitung di security log |
| Menjangkau API relay bertoken dari internet | Listener publik tanpa rute itu (404, diuji dengan token sah); Caddy hanya meneruskan dua rute persis; API bertoken tetap di jaringan `otp-relay` internal |
| Pemantulan isi (XSS/log injection) | Jawaban tetap; `hub.challenge` hanya angka; tidak ada nilai masukan di log |
| Replay pesan bertanda tangan lama | Jendela `timestamp` -300/+60 detik dan deduplikasi ID pesan (KEPUTUSAN-1862, 1864) |
| Pesan ke nomor lain di aplikasi Meta yang sama (misalnya nomor uji) | Sisa risiko kecil: yang diverifikasi tetap nomor pengirim dan token; penyaringan `metadata.phone_number_id` diusulkan sebagai tindak lanjut (TD baru) |

### 8b. Yang perlu disiapkan owner di Meta (tanpa rahasia lewat Telegram)

Teks siap kirim ada di laporan TD-785 dan di `infra/otp-relay/README.md` bagian "Instruksi owner". Ringkasnya: (1) aplikasi Meta dengan WhatsApp, nomor bisnis sudah dipindah ke Cloud API; (2) App Secret diserahkan ke operator lewat skrip di terminal (tidak lewat chat); (3) di App Dashboard > WhatsApp > Configuration isi Callback URL dan Verify token lalu simpan; Meta memverifikasi saat menyimpan `[SRC-1983, usulan]`; (4) langganan bidang `messages` `[SRC-1982, usulan]`; (5) aplikasi dalam Live mode `[SRC-1982, usulan]`.

### 9. Batas laju

| Batas | Nilai (usulan teknis) |
| --- | --- |
| Pembuatan tantangan | Sama dengan mode keluar: per akun 5 per 15 menit, per nomor 10 per 24 jam per kelas, anggaran global per menit (`OTP_RELAY_GLOBAL_PER_MINUTE`) |
| Jeda "Buat kode baru" di Keycloak | 30 detik (tidak ada biaya pesan keluar; jeda mencegah klik beruntun) |
| Pesan masuk per nomor pengirim | 20 per 10 menit; lebihnya diabaikan dan dihitung |
| Pesan masuk global | 600 per menit per host; lebihnya diabaikan dan dihitung |
| Pemeriksaan status per tantangan | 120 (5 menit dengan selang 5 detik = 60); lebihnya tantangan ditutup |
| Tantangan aktif | Paling banyak 50 000 per host; penuh = gagal sementara |

### 10. Audit dan log

- Security log relay (tanpa kode, teks, atau nomor): `mfa_reverse_challenge` (dibuat, ditolak, dibatasi, gagal), `mfa_reverse_inbound` (kelas: `verified`, `mismatch`, `no_challenge`, `no_sender`, `no_code`, `duplicate`, `rate_limited`, `simulator` sebagai sumber), `mfa_reverse_status` (kelas).
- Keycloak: event sukses dan gagal yang sudah ada (LOGIN, LOGIN_ERROR dengan `rs_wa_reason` kelas saja: `reverse_mismatch`, `reverse_expired`, `reverse_proof_invalid`). Audit E-01/E-02 tetap dari event Keycloak yang diambil worker (ADR-032 butir 8). Tidak ada emitter audit baru di relay (relay tanpa database).

### 11. Lokasi data

- Pesan masuk dan nomor pengirim diproses Meta (dan BSP) sebelum sampai ke server; isi pesan dapat diproses di luar Indonesia hingga 60 menit `[SRC-54]` `[SRC-997]`. Pengecualian T4-Q1/CR-007 untuk kode masuk berlaku di semua realm `[USER]` P32-1 A, KEPUTUSAN-651. **Perbedaan dengan mode keluar:** pesan reverse ditulis pengguna dan memuat kode serta frasa konteks, bukan templat autentikasi. Apakah pengecualian P32-1 (yang ditulis untuk "kode masuk") mencakup isi pesan masuk ini perlu konfirmasi user (Q4); usulan bawaan: tercakup, karena isinya tetap hanya kode dan frasa tetap tanpa data kesehatan.
- Di server: tantangan (kode, hash rahasia pengikat, nomor yang diharapkan) hanya di memori relay dan hilang paling lama 5 menit sesudah dibuat; ID pesan penyedia di memori 37 jam (dua host: penyimpanan bersama, TD-769). Tidak ada isi pesan yang disimpan.
- Gerbang production ADR-032 butir 10 tetap berlaku dan ditambah: kontrak BSP memuat keaslian webhook, masa simpan pesan masuk di BSP, dan lokasi pemrosesannya.

### 12. Pengirim keluar lama (usulan keputusan)

- **Usulan bawaan:** jalur kode keluar (`static` dan, nanti, `whatsapp` keluar) dipertahankan di kode tetapi dimatikan lewat konfigurasi. Opsi SPI Keycloak `factor-mode` = `outbound` atau `reverse`. **Tidak ada nilai = `outbound`** selama masa transisi, supaya login sekarang tidak berubah sampai konfigurasi lingkungan diganti; sesudah transisi, bawaannya diusulkan berubah menjadi wajib diisi (tanpa bawaan, gagal-tertutup), pertanyaan Q2.
- Relay melayani kedua jenis rute bila dikonfigurasi; rute reverse hanya aktif bila `OTP_INBOUND` diisi.
- Catatan 2026-12-31 (A32-T10, KEPUTUSAN-4010 dan 4013 `[USER]`): demo dan staging memakai jalur kode keluar dengan adaptor WABLAS (`OTP_SENDER=wablas`, `factor-mode=outbound`); webhook WABLAS tidak dipakai untuk reverse OTP karena tidak punya tanda tangan terdokumentasi. Production tidak berubah (`OTP_SENDER=none`, `OTP_INBOUND=meta_cloud_api`). Rincian: ADR-032 "Addendum 2026-12-31".
- Kelebihan mempertahankan: cadangan bila penyedia hanya mendukung pesan keluar, atau untuk pengguna bernama pengguna (R-1). Kekurangan: dua jalur yang harus diuji.

### 13. Pemulihan dan cadangan

Tidak berubah: kode pemulihan (opsional, ADR-032 butir 7.1), pemulihan lewat tiket support (butir 7.3). Bila penyedia gagal atau pesan masuk tidak sampai, pengguna tanpa kode pemulihan menunggu, tanpa jalan pintas (gagal-tertutup).

## Opsi yang dibandingkan

| Opsi | Ringkas | Dipilih |
| --- | --- | --- |
| A. Reverse OTP di relay, status di memori relay, simulator di relay, adaptor nyata menyusul dengan penyimpanan bersama | Pola relay ADR-032 tetap; demo jalan di satu host; production menunggu penyedia dan penyimpanan bersama | Ya (sesuai TD-159 yang sudah menahan production) |
| B. Penyimpanan tantangan langsung di PostgreSQL lewat `api` | Siap dua host, tetapi butuh tabel baru, hak role, dan jalur Keycloak ke `api` sebelum spesifikasi penyedia diketahui | Ditunda ke ADR penyimpanan bersama |
| C. Kode keluar tetap (status quo) | Tidak sesuai keputusan user | Tidak |

## Konsekuensi

- Tanpa biaya pesan keluar per login (pesan dikirim pengguna). Biaya pesan masuk di BSP `[TIDAK DIKETAHUI]`.
- Pengguna desktop perlu ponsel untuk mengirim pesan (sama dengan mode keluar). Kode QR berisi tautan `wa.me` untuk pengguna desktop: TIDAK dibangun (TD-773). Provider dan tema tidak punya generator QR tanpa dependensi baru: classpath kompilasi provider hanya `keycloak-core`, `keycloak-server-spi`, `keycloak-server-spi-private`, dan `jakarta.ws.rs-api`; generator QR yang dipakai Keycloak untuk halaman TOTP tidak ada di classpath itu, jadi memakainya berarti dependensi Maven baru (minimal lingkup `provided`) beserta entri checksum (ADR-035), dan apakah distribusi Keycloak 26.8.2 memuatnya untuk provider `[TIDAK DIKETAHUI]` (belum diperiksa); tema korporat dan pasien tanpa pustaka skrip. Pilihan sesudah persetujuan dependensi: pustaka QR lingkup `provided` yang sama dengan distribusi Keycloak (bila terbukti ada) di provider, gambar PNG data URI, tampil hanya setelah "Tampilkan QR" (butir 3a).
- Risiko sisa: R-1 (pengguna bernama pengguna WhatsApp tidak dapat diverifikasi lewat nomor), R-2 (phishing relay, butir 6), R-3 (status di memori per host, TD-159), R-4 (Authentication SPI internal, ADR-032).

## Pertanyaan untuk user

- **Q1 (R-1, pengguna bernama pengguna WhatsApp):** A) pengguna itu diminta memakai kode pemulihan atau jalur support; B) ikat BSUID ke akun saat pendaftaran nomor dan cocokkan BSUID sesudahnya (bergantung dukungan BSP); C) cadangan kode keluar ke nomor (butuh templat autentikasi dan biaya per pesan). Rekomendasi: **B bila BSP mendukung BSUID, dengan A sebagai cadangan**; dipastikan setelah nama BSP diketahui.
- **Q2 (pengirim keluar lama):** A) pertahankan, dimatikan konfigurasi (bawaan usulan); B) hapus. Rekomendasi: **A** sampai adaptor penyedia nyata lulus di staging.
- **Q3 (pemberitahuan sesudah verifikasi):** A) tanpa pemberitahuan; B) email ke alamat akun tiap login dengan WhatsApp dari perangkat baru; C) balasan WhatsApp otomatis "Anda baru saja masuk" (pesan keluar, di luar pengecualian P32-1). Rekomendasi: **B** untuk `korporat`, ditunda untuk `pasien` (KEPUTUSAN-895).
- **Q4 (lokasi data):** apakah pengecualian P32-1/KEPUTUSAN-651 mencakup isi pesan masuk (kode + frasa tetap). Rekomendasi: **ya**, dengan teks persetujuan L-20 menyebut pesan masuk.
- **Q6 (kode tersembunyi):** A) kode hanya di `href` tautan (dibangun sekarang); B) pengalihan 303 dari Keycloak sehingga kode tidak ada di HTML (perlu uji perilaku Keycloak). Rekomendasi: **A** sekarang, B dievaluasi di `keycloak-check`.
- **Q5:** nama penyedia, nomor bisnis Ruang Sehat, dan persetujuan teks pesan butir 3.

## Rencana dan status pembangunan (CR-062)

| Bagian | Isi | Status |
| --- | --- | --- |
| R1 | Relay: kode reverse, penyimpanan tantangan, pemrosesan pesan masuk, status dengan bukti, simulator, penjaga, batas laju, test | dibangun (belum di-commit) |
| R2 | Provider Keycloak: opsi `factor-mode`, mesin reverse, klien relay, autentikator login/reset, panel simulator, test | dibangun; test Java menunggu hasil build |
| R3 | Tema: halaman reverse korporat dan pasien, tautan `wa.me` bila nomor bisnis dikonfigurasi | dibangun; pasien tanpa skrip (tombol "Saya sudah mengirim"); TD-773: "Buat kode baru" tombol utama saat tantangan tidak aktif, catatan kecil tanpa jarak huruf, tanpa QR (alasan di Konsekuensi) |
| R4 | `rs-wa-enroll` mode reverse (TD-771): nomor diketik atau pending menjadi pengirim yang diharapkan (`purpose=enroll`), halaman kirim yang sama dengan login (tujuan `enroll`, tombol Ubah nomor), pengirim lain dihitung brute force kategori `otp`, jalur kode keluar tidak pernah dipakai di mode reverse, pengikatan dan email pemberitahuan tidak berubah | dibangun |
| R5 | `keycloak-check` (`KC_CHECK_WA_MODE=reverse ... ephemeral`, TD-772) dan E2E korporat + pasien lewat simulator | dibangun |
| R6 | Adaptor WhatsApp Cloud API langsung dari Meta (KEPUTUSAN-1849 `[USER]` 2026-12-19 14:26 UTC, tanpa BSP): `otp_relay::meta` (verifikasi langganan, tanda tangan atas badan mentah sebelum diurai, payload `messages[]` teks, jendela replay `timestamp` -300/+60 detik, deduplikasi 37 jam, `from` +62 saja) | inti dibangun; TD-785 (butir 8a): listener publik, `OTP_INBOUND=meta_cloud_api`, `OTP_SENDER=none`, penjaga production relay, rahasia OpenBao + policy, snippet Caddy, compose lokal, runbook dan instruksi owner dibangun (belum dipasang di staging/production); penyimpanan bersama (TD-769) menyusul |

## Riwayat revisi

| Tanggal | Revisi | Sumber |
| --- | --- | --- |
| 2026-12-19 | Diusulkan | `[USER]` Telegram 2026-12-19 10:08 UTC; CR-062 |
| 2026-12-19 | R4, R5, TD-773, TD-774 sebagian, inti R6 (Meta langsung) | TD-771 s.d. TD-774; KEPUTUSAN-1849 `[USER]` |
| 2026-12-19 | Butir 8a dan 8b: webhook Cloud API (listener publik di relay, Caddy, rahasia, penjaga production, instruksi owner); batas badan 64 KB butir 8 diganti 3 MiB | TD-785; KEPUTUSAN-1849, KEPUTUSAN-1855 `[USER]`; KEPUTUSAN-1864 |
| 2026-12-31 | Catatan butir 12: demo/staging memakai kode keluar lewat WABLAS (A32-T10) | KEPUTUSAN-4010, KEPUTUSAN-4013 `[USER]` |
