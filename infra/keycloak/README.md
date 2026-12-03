# Keycloak sebagai kode (F1-T31)

Modul kritis T1 (`CLAUDE.md`, ADR-011). Perubahan manual lewat konsol admin dilarang; semua perubahan lewat berkas di sini (`docs/coding-standards.md` §6, KEPUTUSAN-85).

| Berkas | Isi |
| --- | --- |
| `Dockerfile`, `.dockerignore` | Image Keycloak kustom (A32-T2, ADR-032 butir 11, KEPUTUSAN-791): lihat bagian "Image kustom" |
| `keycloak.conf` | Konfigurasi server: parameter Argon2 19456 KB / 2 iterasi / paralelisme 1 `[SRC-526]` `[SRC-527]` |
| `providers/rs-wa-otp/` | Provider Java login WhatsApp HR (ADR-032, ADR-035); dibangun dan diuji langkah verify `keycloak-provider` |
| `realms/pasien.json`, `realms/admin.json` | Realm `pasien` dan `admin` untuk keycloak-config-cli 6.5.1 `[SRC-520]` |
| `test/keycloak_check.py`, `test/kc_http.py` | Test konfigurasi (Admin REST) dan perilaku (OIDC, halaman login), pustaka standar Python 3 |
| `themes/ruang-sehat/login/` | Tema login Ruang Sehat (F1-T35): lihat bagian "Tema login" |
| `themes/ruang-sehat-korporat/login/` | Tema login realm `korporat` (CR-044): halaman masuk HR dua kolom sesuai desain user, memperluas `ruang-sehat`; lihat bagian "Tema login korporat" |
| `themes/ruang-sehat-korporat/email/` | Tema email realm `korporat` (TD-81, KEPUTUSAN-610): memperluas `ruang-sehat`, teks pemberitahuan password diubah untuk HR |
| `themes/ruang-sehat/email/` | Tema email Ruang Sehat (TD-27): hanya pesan email pemberitahuan password diubah; lihat bagian "Atur ulang password: sesi dan pemberitahuan" |
| `test/SmtpSink.java` | Penangkap SMTP khusus test tanpa TLS, dipakai mode `compose` (bukan relay ADR-026) |
| `test/SesTiruan.java` | Tiruan SES API v2 HTTPS khusus test (mode `ephemeral`): memvalidasi SigV4, menyimpan MIME yang diterima, jawaban galat dapat diatur (F1-T36) |

Menerapkan dan menguji:

```sh
docker compose -f infra/local/compose.yaml up -d --wait keycloak   # pull_policy: build: image dibangun setiap up (SRC-1597)
docker compose -f infra/local/compose.yaml --profile alat run --rm keycloak-config   # terapkan saja
bash scripts/keycloak-check.sh compose     # terapkan + test ke Keycloak compose (gagal bila tidak sehat)
bash scripts/keycloak-check.sh ephemeral   # Keycloak sekali pakai, untuk CI/verify
```

Mode `ephemeral` menguji jalur email ADR-026 end-to-end tanpa AWS: Keycloak (realm apa adanya, STARTTLS ke `email-relay:2525`) → `rs-backend email-relay` (dibangun `cargo build`, sertifikat dari CA uji yang dibangkitkan `openssl` saat test) → `SesTiruan.java` (HTTPS, memvalidasi SigV4). Kunci akses contoh fiktif AWS dibaca relay dari OpenBao dev sekali pakai. Semua kontainer bantu berbagi namespace jaringan Keycloak (hanya 127.0.0.1). Mode `compose` tetap memakai penangkap SMTP tanpa TLS lewat fixture realm sementara, karena Keycloak compose tidak memuat CA uji.

## Image kustom (A32-T2)

`Dockerfile` tiga tahap mengikuti panduan resmi "Running Keycloak in a container" `[SRC-996]`: (1) JAR provider `rs-wa-otp` dibangun dengan image Maven dan daftar checksum terkunci yang sama dengan langkah verify `keycloak-provider` (ADR-035; test provider dijalankan verify, tidak diulang di build image); (2) JAR, `keycloak.conf`, dan kedua tema disalin sebelum `kc.sh build` dengan opsi build `KC_DB=postgres` dan `KC_HEALTH_ENABLED=true`; (3) hasil build disalin ke image dasar yang sama, entrypoint `kc.sh`. Kedua image dasar dipin digest; pin Keycloak di sini satu-satunya di repo (dibaca juga oleh test integrasi BFF dan kontainer bantu `keycloak-check`). Konteks build dibatasi daftar izin `.dockerignore` (dari `.mvn` hanya `maven.config` dan `checksums/`).

**Penguncian (KEPUTUSAN-792).** Image dasar memberi uid 1000 dan grup 0 (pengguna `keycloak`) izin tulis atas seluruh distribusi. Di image ini, sesudah `kc.sh build`, seluruh `/opt/keycloak` termasuk direktori itu sendiri milik root tanpa izin tulis grup dan lainnya, kecuali `data/` (milik 1000:0, dapat ditulis). Pengguna `keycloak` tidak dapat mengubah, mengganti nama, atau menambah berkas di `providers`, `conf`, `themes`, `lib` (termasuk hasil augmentasi `lib/quarkus`), dan `bin`. Akibatnya image hanya dapat dijalankan `start --optimized`: `start-dev` menulis ulang `lib/quarkus` saat start dan gagal (AccessDeniedException).

- Compose lokal (`keycloak`, image `ruang-sehat/keycloak:lokal`, `pull_policy: build`: Compose membangun image pada setiap `up`, juga bila image sudah ada `[SRC-1597]`, jadi flag `--build` tidak diperlukan dan setiap `up` butuh jaringan ke Maven Central dan registry image dasar) dan `keycloak-check.sh ephemeral` menjalankan `start --optimized --http-enabled=true --hostname-strict=false`. HTTP dan `hostname-strict=false` hanya argumen lokal, tidak dibakukan di image. Tidak ada volume yang menimpa `conf`, `themes`, atau `providers`.
- `keycloak-check` mode ephemeral membangun image saat test, merujuknya lewat ID image (bukan tag), lalu memeriksa isinya: uid 1000, JAR provider ada dan tercatat "(Persisted)" di `kc.sh show-config`, opsi build basis data dan kesehatan, kedua tema ada, `find /opt/keycloak -path /opt/keycloak/data -prune -o -writable -print` kosong, JAR/konfigurasi/tema tidak dapat ditulis, `providers`/`conf`/`themes`/`lib`/`bin` tidak dapat diganti nama. PostgreSQL sekali pakai menjadi pemilik namespace jaringan; Keycloak dan kontainer bantu bergabung ke namespace itu.
- Rencana, belum ada: opsi runtime staging dan production (hostname, header proxy di belakang Caddy, TLS) di A32-T9/EN-15; build image di CI, pemindaian Trivy/osv, push GHCR, rujukan digest, dan tanda tangan cosign di EN-15 untuk semua image (KEPUTUSAN-791, TD-171).
- Build image butuh jaringan ke Maven Central (artefak diperiksa daftar checksum) dan registry image dasar.

## Autentikator kode WhatsApp (A32-T4)

Provider `rs-wa-otp` memuat dua autentikator (ADR-032 butir 3 dan 4). Keduanya belum dipasang di alur realm mana pun; pemasangan di realm `korporat` milik A32-T6. Sampai saat itu hanya `keycloak-check ephemeral` yang memakainya, lewat alur uji sementara yang diikat ke klien uji (override alur browser), sehingga alur realm tidak berubah.

- `rs-wa-gate` (KEPUTUSAN-762 dan KEPUTUSAN-796; formulir kata sandi dengan gerbang): di alur menggantikan `auth-username-password-form` dan selalu mendahului `rs-wa-otp-form`. Autentikator password bawaan Keycloak 26.8.2 dijalankan apa adanya (dibungkus lewat factory-nya); sesudah password valid, akun tanpa `rs_wa_phone` terverifikasi, hanya dengan `rs_wa_phone_pending`, atau dengan `rs_wa_reset_pending` ditolak persis seperti password salah: sukses ditahan, lalu penanganan password salah Keycloak (`badPasswordHandler`) ditiru pada permintaan yang sama, tanpa `resetFlow`. Hasilnya identik juga dengan `login_hint`, cookie `KEYCLOAK_REMEMBER_ME`, `rememberMe=on`, dan autentikasi ulang `prompt=login` (`keycloak-check` membandingkan DOM termasuk nilai isian). Kegagalan dihitung brute force kategori `password`; alasan hanya di detail event `rs_wa_gate`. Nama catatan dan pesan internal Keycloak yang ditiru wajib diperiksa ulang setiap naik versi (TD-177). Passkeys aktif di realm membuat gerbang gagal-tertutup.
- `rs-wa-otp-form` (kategori referensi `otp`, KEPUTUSAN-761): meminta tantangan ke `otp-relay`, menyimpan satu catatan sesi `rs-wa-otp.challenge` (ID tantangan, salt, MAC, ID kunci, kedaluwarsa, penghitung salah; tanpa kode dan nomor), memeriksa kode dengan MAC waktu-konstan, menghapus catatan saat berhasil (sekali pakai), sesudah 5 kode salah, atau saat kedaluwarsa. Kode salah memakai `failureChallenge`, jadi dihitung brute force realm. Kirim ulang lewat tombol, jeda 60 detik diperiksa sebelum relay dipanggil (KEPUTUSAN-760); sesudah relay gagal sementara jedanya 5 detik (KEPUTUSAN-797). Umur kode di layar dari `expires_in_s` relay (menit, dibulatkan ke atas). Relay mati, waktu habis, jawaban salah bentuk, ID kunci tidak dikenal, atau pengirim `static` di luar `local`/`staging` menampilkan "Kode belum dapat dikirim" tanpa jalan pintas. `configuredFor` hanya membaca `rs_wa_phone`; `isUserSetupAllowed` false.
- Konfigurasi (KEPUTUSAN-793): opsi SPI `spi-authenticator--rs-wa-otp-form--<opsi>`, lokal dan di `keycloak-check` lewat variabel `KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__<OPSI>` (pemetaan dan penyamaran nilai di `kc.sh show-config` diperiksa 2026-12-03): `DEPLOY_ENV` (`local`/`staging`; lainnya production), `RELAY_URL` (`https://`), `RELAY_CA_FILE`, `RELAY_TOKEN`, `MAC_KEY_ID`, `MAC_KEY`, opsional `MAC_KEY_PREVIOUS_ID`/`MAC_KEY_PREVIOUS` selama rotasi. Konfigurasi tidak sah tidak menggagalkan start; log hanya menyebut nama opsi. Penyerahan di staging dan production milik A32-T9.
- TLS ke relay (KEPUTUSAN-794): klien `java.net.http` yang hanya memercayai CA `RELAY_CA_FILE`, verifikasi nama host bawaan, TLSv1.3, tanpa proxy dan pengalihan, batas 7 detik, badan jawaban maksimal 2048 byte.
- Templat `themes/ruang-sehat-korporat/login/login-rs-wa-otp.ftl` fungsional; tata letak final, hitung mundur, dan teks milik A32-T8.

## Isi kedua realm

Sama di `pasien` dan `admin`, kecuali batas sesi dan klien:

- **Pendaftaran bawaan mati** (`registrationAllowed: false`), email sebagai username, profil user hanya `username` dan `email` yang hanya dapat diubah admin (lewat backend), required action Update Email/Update Profile mati (KEPUTUSAN-201, ADR-011 butir 6).
- **Brute force sementara**: 5 gagal, kunci 900 detik, strategi linear, Max Wait 900 detik, Failure Reset Time 12 jam, Quick Login Check bawaan (KEPUTUSAN-190) `[SRC-521]` `[SRC-525]`. Hitungan gagal kembali nol hanya setelah login berhasil atau Failure Reset Time, sehingga satu gagal setelah kunci berakhir langsung mengunci lagi (US-103 AC3 revisi, KEPUTUSAN-285; test `cek_pasca_kunci`).
- **Token**: Revoke Refresh Token aktif dengan `refreshTokenMaxReuse` 0, token akses 300 detik. Sesi `pasien` 30 hari/90 hari, `admin` 30 menit/12 jam (ADR-011 butir 7).
- **MFA wajib**: alur `rs-browser-mfa` mengikuti pola dokumentasi "Conditional 2FA sub-flow with OTP default" `[SRC-523]`. User yang punya OTP atau kode pemulihan wajib memasukkan salah satunya; user tanpa faktor kedua dipaksa Configure OTP sebelum kode otorisasi terbit `[SRC-524]`. Configure OTP memakai `add-recovery-codes`, sehingga kode pemulihan wajib dibuat setelah TOTP dan tersimpan sebagai required action user (KEPUTUSAN-203) `[SRC-522]`. Kebijakan OTP TOTP SHA1 6 digit 30 detik, kode tidak dapat dipakai ulang (KEPUTUSAN-85).
- **Atur ulang password tidak melewati MFA**: alur `rs-reset-credentials-mfa` meminta OTP atau kode pemulihan setelah tautan email dibuka dan sebelum Reset Password. Langkah bawaan `reset-otp` (yang mengatur ulang OTP) tidak dipakai (KEPUTUSAN-199, US-103 AC4e) `[SRC-521]`. Tautan berlaku 60 menit. Eksekusi `reset-credential-email` memakai `force-login=true` (`rs-reset-email-force-login`), sehingga setelah password baru tersimpan pengguna tidak otomatis masuk dan harus masuk lewat alur biasa (US-103 AC4d, F1-T74) `[SRC-680]`. OTP salah di alur ini dihitung penguncian `[SRC-682]`.
- **Verifikasi email lebih dulu**: required action Verify Email berprioritas 5, sebelum Configure OTP (10), sehingga TOTP tidak dapat didaftarkan pada akun yang emailnya belum terverifikasi (review keamanan F1-T31, cegah pre-account hijack).
- **Konsol akun Keycloak tertutup**: klien `account-console` nonaktif dan default role tanpa `account/manage-account`, supaya ubah password/TOTP tidak lewat konsol akun di luar alur aplikasi.
- **Direct grant**: tidak ada klien dengan grant password (termasuk `admin-cli` realm), dan alur `rs-direct-grant-mfa` tetap mewajibkan OTP bila kelak diaktifkan tanpa sengaja.
- **Pesan login seragam** (US-103 AC2): realm override pesan `invalidUserMessage`, `accountDisabledMessage`, `accountTemporarilyDisabledMessage`, `accountPermanentlyDisabledMessage` ke satu teks `[DOK: wireframes/k01-korporat-hr.html]`. Tema bawaan menampilkan teks itu di posisi berbeda untuk akun nonaktif (banner) dibanding password salah (galat isian); struktur halaman disamakan oleh tema `ruang-sehat` (F1-T35, bagian "Tema login").
- **SMTP** ke relay internal ADR-026: STARTTLS wajib, tanpa AUTH, tanpa `debug`, host/port/pengirim dari variabel lingkungan (KEPUTUSAN-231). Relay: `rs-backend email-relay` (F1-T36, crate `crates/email-relay` + adaptor `crates/ses`). Sertifikat relay dari CA internal dipercaya Keycloak lewat `conf/truststores`/`KC_TRUSTSTORE_PATHS` dengan `tls-hostname-verifier` `DEFAULT` `[SRC-583]`.
- **Event** login dan admin disimpan 7 hari, tanpa detail representasi admin (ADR-011 butir 10). Event login diambil `rs-backend worker` lewat Admin REST dengan klien `rs-backend-event-reader` (F1-T34). Event menyimpan `details.username` (= email) dan ID token; backend tidak menyalinnya ke audit (`apps/rs-backend/src/modules/identity/domain.rs`).

Klien:

| Realm | Klien | Jenis | Catatan |
| --- | --- | --- | --- |
| `pasien` | `rs-pasien-mobile` | Publik | Authorization Code + PKCE S256 wajib, redirect URI tepat satu dari `RS_KC_PASIEN_MOBILE_REDIRECT_URI` (ADR-011 butir 7, RFC 8252) |
| `admin` | `rs-backoffice-bff`, `rs-portal-bff` | Rahasia | Authorization Code + PKCE S256, secret dari `RS_KC_*_BFF_SECRET` (lokal: `infra/local/.env`; staging/production: OpenBao lewat skrip deploy) |
| `pasien`, `admin`, `korporat` | `rs-backend-event-reader` | Rahasia, service account | Pengambil event `rs-backend worker` (F1-T34, ADR-011 butir 10; realm `korporat` termasuk realm bawaan sejak F1-T109, KEPUTUSAN-380): hanya client credentials, `fullScopeAllowed` mati, peran service account dan scope mapping hanya `realm-management/view-events`, cakupan bawaan hanya `kc-admin-api` (audience Admin REST yang diwajibkan Keycloak 26.8.2). Secret dari `RS_KC_EVENT_READER_<REALM>_SECRET` (satu per realm); di sisi backend dibaca sebagai `KEYCLOAK_EVENT_SECRET_<REALM>` (`PASIEN`, `ADMIN`, `KORPORAT`, ketiganya wajib dengan daftar realm bawaan). `KEYCLOAK_EVENT_REALMS` eksplisit yang menghilangkan realm bawaan padahal secret realm itu diset ditolak saat start |

Audience API backend dan pemeta klaim belum diatur; ditetapkan bersama validasi token F1-T32.

Impor keycloak-config-cli dijalankan tanpa cache, tetapi hanya menimpa atribut yang ada di JSON: klien atau IdP tambahan buatan manual tidak terhapus. `scripts/keycloak-check.sh` GAGAL bila ada klien di luar konfigurasi (ditambah klien bawaan Keycloak) atau IdP apa pun.

## Tema login (F1-T35)

Tema `ruang-sehat` (jenis `login`, parent `keycloak.v2`, SRC-630, SRC-631), dipakai realm `pasien` dan `admin` (`loginTheme`), satu bahasa Indonesia (`supportedLocales: ["id"]`, tanpa pemilih bahasa). Mencakup login, Lupa password, OTP dan kode pemulihan, pendaftaran TOTP, verifikasi email, dan ubah password (aktivasi undangan) lewat templat bawaan yang distel oleh `messages_id.properties` dan CSS.

- `theme.properties`: `parent=keycloak.v2`, `locales=id`, `darkMode=false`, `styles` = `css/styles.css css/tokens.css css/ruang-sehat.css`.
- `resources/css/tokens.css`: salinan persis `web/packages/ui/src/tokens.css`; test membandingkan isi yang disajikan Keycloak dengan berkas sumber. Perbarui salinan ini bila token berubah.
- `login.ftl`: satu-satunya templat yang ditimpa. Galat login digambar sebagai satu blok `#kc-login-error` (`role="alert"`) untuk semua kegagalan (password salah, akun tidak ada, terkunci, nonaktif), tanpa galat per isian, sehingga DOM identik (UP-73, TD-16). Pesan dari kunci tema `rsLoginGagal`; realm override pesan tetap dipasang sebagai lapis kedua.
- Tanpa skrip, font, atau aset pihak ketiga: semua sumber daya dari Keycloak sendiri; font sistem. CSP Keycloak tidak diubah (`frame-src 'self'; frame-ancestors 'self'; object-src 'none';`, diuji).
- Dipasang dengan mount `infra/keycloak/themes/ruang-sehat` ke `/opt/keycloak/themes/ruang-sehat` (compose dan `scripts/keycloak-check.sh ephemeral`).

## Tema login korporat (CR-044)

Tema `ruang-sehat-korporat` (jenis `login`, `parent=ruang-sehat`) dipakai **hanya** realm `korporat` (`loginTheme`); `pasien` dan `admin` tetap `ruang-sehat` (test: halaman login mereka tidak memuat berkas tema korporat). Desain: `masukan-desain/korporat-login-2026-11-28/` (data dari user; teks, warna, jarak, dan tipografi diikuti apa adanya, daftar penyimpangan di KEPUTUSAN-505–509, TD-79, TD-80).

- `template.ftl`: salinan `template.ftl` keycloak.v2 26.8.2 dengan parameter `rsSplit` (true hanya untuk `login.ftl`): dua kolom (panel merek: "Portal HR", judul, deskripsi, foto, tiga manfaat; kartu masuk). Halaman alur lain (Lupa password, OTP, kode pemulihan, ubah password, info, galat) tetap templat induk dalam kartu tunggal dengan kepala merek yang sama dan CSS yang sama. Skrip yang dimuat identik dengan bawaan: CSP Keycloak tidak diubah (`frame-src 'self'; frame-ancestors 'self'; object-src 'none';`, diuji) dan tema tidak menambah skrip. Tampil/sembunyi kata sandi memakai modul bawaan `passwordVisibility.js` lewat `data-password-toggle`.
- `login.ftl`: id formulir/isian/tombol sama dengan bawaan (`kc-form-login`, `username`, `password`, `kc-login`). Galat login tetap SATU blok `#kc-login-error` `role="alert"` identik untuk semua kegagalan (UP-73 opsi B, US-103 AC2, TD-16), tanpa `aria-invalid`; kedua isian memakai `aria-describedby="kc-login-error"` saat gagal.
- `resources/css/korporat.css`: CSS biasa (tanpa Tailwind). Font `resources/fonts/` (Instrument Sans, Alata; Fontsource, SIL OFL 1.1, berkas sama dengan `web/situs`), ikon Material Symbols sebaris dan mask CSS (Apache-2.0, `resources/img/LICENSE-material-symbols-apache-2.0.txt`), logo dan ikon manfaat dari desain, foto panel `resources/img/tim-hr.webp` (SRC-1004).
- Tautan "Daftarkan perusahaan": `rsDaftarUrl=${env.RS_KC_KORPORAT_DAFTAR_URL}` di `theme.properties`. **Variabel wajib** diset pada kontainer Keycloak (lokal: `infra/local/compose.yaml`, bawaan `http://127.0.0.1:3002/daftar`; CI: `scripts/keycloak-check.sh`; staging/production: skrip deploy, URL mutlak halaman `/daftar` web korporat). Bila tidak diset, tautan disembunyikan dan `keycloak-check.sh` GAGAL. Di staging/production nilainya WAJIB `https://` (templat hanya menerima `https://`, `http://127.0.0.1`, `http://localhost`); skrip deploy harus memberinya.
- Ingat perangkat (KEPUTUSAN-506): realm `korporat` `rememberMe: true` dengan `ssoSessionIdleTimeoutRememberMe=1800` dan `ssoSessionMaxLifespanRememberMe=43200` (sama dengan batas biasa; NFR-SEC-04 dan US-1904 AC6 tidak berubah). Efeknya hanya cookie SSO persisten. Sesi aplikasi web korporat tetap dibatasi BFF (idle 30 menit, mutlak 12 jam). MFA tidak dilewati dan Keluar mengakhiri sesi yang diingat (`cek_ingat_perangkat`). Kotak itu juga membuat cookie `KEYCLOAK_REMEMBER_ME` (email HR) persisten, yang tidak dihapus Keluar jalur BFF (KEPUTUSAN-506). Satu berkas skrip `resources/js/rsPasswordPressed.js` menyelaraskan `aria-pressed`; tidak ada skrip sebaris.
- Dipasang dengan mount `infra/keycloak/themes/ruang-sehat-korporat` ke `/opt/keycloak/themes/ruang-sehat-korporat` (compose dan `scripts/keycloak-check.sh ephemeral`), berdampingan dengan tema `ruang-sehat`. Pemaketan production (JAR) tetap `[TIDAK DIKETAHUI]` seperti tema `ruang-sehat`.

## MFA pasien dan tema pendaftaran TOTP (F1-T72, F1-T73)

- Konfigurasi MFA realm `pasien` sama dengan `admin` (bagian "Isi kedua realm"); `keycloak_check.py` menguji untuk keduanya: login pasien tanpa OTP tidak menerbitkan kode otorisasi, OTP salah dan kode pemulihan salah dihitung penguncian (5 gagal mengunci, E-02 `user_temporarily_disabled` tercatat), kode pemulihan bekas ditolak, meninggalkan pendaftaran TOTP atau kode pemulihan tidak memberi akses.
- Tema menimpa `login-otp.ftl` dan `login-recovery-authn-code-input.ftl` untuk petunjuk menghubungi Layanan Pelanggan (US-103 AC8; tanpa nomor atau alamat, kontak final `[TIDAK DIKETAHUI]`), serta `login-recovery-authn-code-config.ftl` untuk teks pembaca layar dan format tanggal berbahasa Indonesia `[SRC-681]`. Kode QR, kunci teks (mode manual), dan 12 kode pemulihan yang ditampilkan sekali memakai templat bawaan; hasilnya diuji.
- Klaim `acr` token akses bernilai `1` untuk login password+OTP dan tanpa `amr` `[SRC-682]`: backend tidak dapat memastikan OTP dari token. Pemetaan Level of Assurance (acr ke LoA) belum dikonfigurasi; kontrol kompensasinya di bagian "Kontrol kompensasi `acr`=1 tanpa `amr`" di bawah.

## Atur ulang password: sesi dan pemberitahuan (TD-27, US-103 AC4d)

Rantai setelah password baru tersimpan lewat tautan atur ulang (realm `pasien` dan `admin`):

1. **Sesi Keycloak berakhir seketika.** Bawaan `keycloak.v2` menampilkan kotak "keluar dari perangkat lain" yang **tidak** tercentang, sehingga atur ulang tidak mengakhiri sesi lain kecuali pengguna mencentangnya. Tema menimpa `login-update-password.ftl`: bila bukan aksi dari aplikasi (atur ulang, aktivasi undangan), formulir selalu mengirim `logout-sessions=on` sebagai isian tersembunyi, tanpa pilihan, dengan kalimat pemberitahuan; bila aksi dari aplikasi (`kc_action`, US-103 AC6, F1-T76), kotak tampil dan tercentang bawaan (KEPUTUSAN-198 butir 2). `UpdatePassword` 26.8.2 lalu mengakhiri semua sesi lain pengguna, online dan offline (fitur `logout-all-sessions:v1` tidak aktif), dan memancarkan satu event `LOGOUT` per sesi dengan `sessionId` dan detail `logout_triggered_by_required_action=UPDATE_PASSWORD` `[SRC-770]`. Token penyegar sesi lama langsung ditolak (`invalid_grant`, diuji).
2. **Token akses sesi lama ditolak backend paling lambat satu putaran pengambil event.** `rs-backend worker` (F1-T34, tiap 60 detik) mencatat `session_revocation` (alasan `logout`) untuk setiap event `LOGOUT` sukses bersesi milik akun yang dikenal, di transaksi yang sama dengan E-03, lalu menyalinnya ke Valkey (`WORKER_VALKEY_URL`). Berlaku sampai waktu event + 360 detik (umur token akses 300 detik + kelonggaran jam). Valkey mati: baris PostgreSQL tetap dibaca API lewat jalur cadangan (RT-18); salinan dibangun ulang setiap kali worker memperoleh kunci pengambil (`apps/rs-backend/src/modules/identity/jobs.rs`, test `apps/rs-backend/tests/identity_password_reset_sessions.rs`).
3. **E-04** tercatat dari `UPDATE_CREDENTIAL` (`credential_type=password`, aksi `password_changed`) tanpa nilai kredensial; salinan usang `UPDATE_PASSWORD` tidak diambil supaya tidak tercatat ganda (`domain.rs`). Event `RESET_PASSWORD` sukses tidak dipancarkan saat password baru tersimpan lewat alur ini (diamati `scripts/keycloak-check.sh`, `[SRC-772]`), sehingga aksi audit tidak membedakan atur ulang dari ubah password; keduanya E-04.
4. **Email pemberitahuan** lewat listener event bawaan `email` (realm `eventsListeners: ["jboss-logging", "email"]`, `emailTheme: ruang-sehat`; realm `korporat`: `emailTheme: ruang-sehat-korporat`, TD-81), dikirim Keycloak lewat SMTP realm ke relay ADR-026. `keycloak.conf` membatasi listener ke event `UPDATE_PASSWORD` saja (`spi-events-listener--email--include-events`); tanpa itu listener juga mengirim email untuk `LOGIN_ERROR` dan perubahan OTP `[SRC-771]`. Email dikirim setelah transaksi Keycloak selesai, hanya bila email akun terverifikasi; kegagalan kirim hanya tercatat di log server Keycloak (tanpa coba ulang, sama dengan email Keycloak lain, ADR-026). Teks di `themes/ruang-sehat/email/messages/messages_id.properties` bertanda DRAF (belum ditetapkan PRD): tanpa waktu (zona JVM bukan WIB), tanpa alamat IP, tanpa tautan; kontak Layanan Pelanggan final `[TIDAK DIKETAHUI]`. Email yang sama juga terkirim saat aktivasi undangan admin dan ubah password saat login (AC6, F1-T76), karena ketiganya memakai required action yang sama; teksnya netral ("diatur ulang atau diubah").

Batas yang diketahui:
- **Logout Admin REST (KEPUTUSAN-198 butir 1) tidak dipakai.** Realm `pasien` belum memiliki klien berhak `manage-users` di cabang ini, dan klien `rs-backend-admin-manager` realm `admin` masih bergerbang TD-26; menambah klien `manage-users` baru dilarang (TD-26/TD-30). Pengakhiran sesi Keycloak memakai mekanisme bawaan `UpdatePassword` (butir 1). Isian tersembunyi itu dapat dihapus oleh pengguna yang sedang mengatur ulang (sudah lolos email dan OTP) dengan memanipulasi permintaan; akibatnya hanya sesi miliknya sendiri yang tetap hidup.
- Atur ulang lewat Admin REST `reset-password` (bukan alur email) tidak mengakhiri sesi dan tidak dipakai backend saat ini.
- Batas 2 menit bergantung pada pengambil event sehat; keterlambatan lebih dari 5 menit memicu `idp_event_pull_delayed` (ADR-011 butir 10).

## Ubah password saat login (F1-T76, US-103 AC6)

Realm `pasien` dan `admin` (realm `korporat` di luar cakupan F1-T76, TD-112). Mekanisme: required action bawaan Update Password yang dipanggil aplikasi lewat permintaan otorisasi biasa dengan `kc_action=UPDATE_PASSWORD` (Application Initiated Action) `[SRC-1008]` `[SRC-1010]`. Aplikasi (BFF backoffice, F1-T79; aplikasi pasien, repositori mobile) mengirim juga `prompt=login`, tetapi penegakannya tidak bergantung pada parameter itu.

- **Password lama digantikan autentikasi ulang** (`[KEPUTUSAN-585]`, `[USER]` 2026-11-30 "A"). `UpdatePassword` 26.8.2 hanya membaca `password-new` dan `password-confirm` `[SRC-1008]`. Kebijakan password realm memuat `maxAuthAge(0)`, sehingga setiap `kc_action=UPDATE_PASSWORD` membuat cookie SSO tidak cukup: pengguna wajib memasukkan password saat ini lalu OTP (atau satu kode pemulihan) lewat alur `rs-browser-mfa` sebelum formulir password baru tampil `[SRC-1009]` `[KEPUTUSAN-630]`. Nama pengguna terkunci ke pengguna sesi; mengetik email dan password akun lain di formulir itu tidak berpindah akun (diuji).
- Password saat ini atau OTP yang salah dihitung penguncian brute force seperti login biasa, dengan pesan seragam.
- Formulir password baru (`login-update-password.ftl`, cabang `isAppInitiatedAction`): kotak "Keluar dari perangkat lain" tampil dan tercentang bawaan, tombol Batal mengembalikan `kc_action_status=cancelled` tanpa perubahan (KEPUTUSAN-198 butir 2). Kotak tercentang: `UpdatePassword` mengakhiri sesi Keycloak lain seketika (token penyegar lain `invalid_grant`), sesi yang sedang dipakai tetap berjalan, dan event `LOGOUT` per sesi lain menjadi `session_revocation` lewat pengambil event (rantai sama dengan bagian "Atur ulang password"). Kotak tidak dicentang: sesi lain tetap hidup (pilihan pengguna).
- Kebijakan NFR-SEC-03 yang terpasang (panjang 8–128, bukan email) menolak password baru dengan event `UPDATE_CREDENTIAL_ERROR`; sukses → `UPDATE_CREDENTIAL` (`credential_type=password`), dipetakan backend ke E-04 tanpa nilai kredensial (`domain.rs`), dan email pemberitahuan "password diubah" terkirim lewat listener `email`.
- Pesan halaman autentikasi ulang: kunci `reauthenticate` di `messages_id.properties` (DRAF).
- **CR-048** (keputusan user 2026-11-30 15:22: OTP lewat WhatsApp di semua realm menggantikan aplikasi autentikator): `maxAuthAge(0)` tetap berlaku; faktor kedua saat autentikasi ulang mengikuti alur MFA realm, sehingga akan menjadi OTP WhatsApp setelah CR-048 diterapkan. Teks `reauthenticate` (menyebut aplikasi autentikator) ikut disesuaikan saat itu (TD-111).
- Aksi yang dimatikan di realm (misalnya `UPDATE_EMAIL`, `delete_account`) tidak dijalankan walau diminta lewat `kc_action`: Keycloak mengembalikan `kc_action_status=error` `[SRC-1010]`. Daftar aksi yang boleh diminta aplikasi tetap dibatasi di BFF (F1-T79).
- Test: `keycloak_check.py` `cek_ubah_password_saat_login` dan `cek_ubah_password_pilihan` (positif dan negatif: tanpa autentikasi ulang, password saat ini salah, akun lain disisipkan, OTP salah, `prompt=none` (harus kembali dengan `error=login_required`/`interaction_required`), kebijakan dilanggar, password baru kosong, ulangan berbeda, batal, kotak tidak dicentang, aksi dimatikan).

## Kontrol kompensasi `acr`=1 tanpa `amr` (TD-27)

Token akses realm `pasien` dan `admin` memuat `acr`=`1` setelah password+OTP dan tidak memuat `amr` `[SRC-682]`, sehingga backend tidak dapat membuktikan dari token bahwa OTP sudah dimasukkan. Backend tidak membaca `acr`/`amr`; jaminan MFA berasal dari konfigurasi realm yang diuji `scripts/keycloak-check.sh` dan tidak dapat diubah di luar berkas ini:

- Token untuk pengguna hanya terbit lewat alur browser `rs-browser-mfa` (Authorization Code + PKCE S256), yang mewajibkan OTP atau kode pemulihan, dan memaksa Configure OTP bagi pengguna tanpa faktor kedua sebelum kode otorisasi terbit.
- Direct grant (grant password) mati di semua klien termasuk `admin-cli`; alur `rs-direct-grant-mfa` tetap mewajibkan OTP bila kelak diaktifkan tanpa sengaja. Implicit, device, dan CIBA mati di semua klien buatan proyek.
- Atur ulang password (`rs-reset-credentials-mfa`) meminta OTP sebelum password baru dan tidak menerbitkan token (`force-login`).
- Tanpa IdP eksternal, tanpa pendaftaran bawaan, konsol akun mati; klien layanan (`rs-backend-*`) hanya client credentials tanpa pengguna manusia.
- Deteksi drift: `keycloak-check.sh` GAGAL bila ada klien atau IdP di luar konfigurasi, atau alur/klien di atas berubah.

Sisa risiko: perubahan manual di konsol admin di antara dua pemeriksaan drift. Pemetaan LoA (`acr` 2 untuk OTP) dapat menggantikan kontrol ini bila reviewer keamanan memintanya.

## Belum diketahui dan temuan terbuka

- Pemaketan tema untuk production (JAR dengan `META-INF/keycloak-themes.json` di `providers/`, SRC-630) dan nilai cache tema: ditetapkan bersama skrip deploy `[TIDAK DIKETAHUI]`; sejak A32-T2 tema disalin sebagai direktori ke image kustom (`Dockerfile`), dan hanya test integrasi BFF yang memasangnya ke image dasar.
- Tema belum diuji dengan peramban sungguhan (kontras, reflow 320 px, pembaca layar): hanya DOM, header, dan aset yang diuji otomatis; uji manual `[TIDAK DIKETAHUI]`.

- Daftar kata sandi umum/bocor dan lisensinya untuk kebijakan "Password blacklist" (KEPUTUSAN-188) `[TIDAK DIKETAHUI]`; kebijakan `passwordBlacklist` belum dipasang.
- Dukungan resmi keycloak-config-cli 6.5.1 (build klien 26.5.5) untuk Keycloak 26.8.2 `[TIDAK DIKETAHUI]`; kecocokan dibuktikan `scripts/keycloak-check.sh`.
- `sslRequired` tetap `external` (sama dengan bawaan) agar lokal dapat memakai HTTP; nilai untuk production di belakang Caddy ditetapkan bersama skrip deploy.
