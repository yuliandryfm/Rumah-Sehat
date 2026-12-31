# otp-relay: webhook WhatsApp Cloud API (reverse OTP)

TD-785, ADR-037 butir 8a dan 8b (usulan, menunggu review T1). Penyedia: WhatsApp Cloud API langsung dari Meta, tanpa BSP (KEPUTUSAN-1849 `[USER]`); nomor bisnis owner dipindah ke Cloud API (KEPUTUSAN-1855 `[USER]`). Berkas ini **usulan**: belum ada yang dipasang atau dijalankan di staging maupun production.

## Susunan

```
Meta (HTTPS, sertifikat sah) -> Caddy host webhook -> listener webhook otp-relay (HTTP, jaringan Docker khusus Caddy)
                                                          |
Keycloak -> listener HTTPS otp-relay (token pembawa, jaringan internal `otp-relay`) -> penyimpanan tantangan yang sama
```

- Satu proses `rs-backend otp-relay`, dua listener. Listener webhook hanya punya `GET`/`POST /v1/webhooks/whatsapp/inbound`; API bertoken (`/otp/v1/*`) hanya di listener HTTPS untuk Keycloak.
- Caddy: `infra/caddy/snippets/whatsapp-webhook.caddy` (batas badan 3 MiB dan badan disangga penuh sebelum diteruskan, path persis, query `POST` dibuang, `GET` tidak dicatat di log akses karena query memuat verify token). Host webhook khusus diusulkan berisi snippet ini dan `respond 404` saja.
- Jaringan production: jaringan Docker webhook hanya memuat Caddy dan **port webhook relay** (`OTP_WEBHOOK_BIND`). Relay production tidak berbagi namespace jaringan dengan OpenBao atau layanan lain; pola `network_mode: service:openbao` di `infra/local/compose.meta-webhook.yaml` hanya untuk laptop (OpenBao dev). Listener HTTPS bertoken relay tetap di jaringan internal `otp-relay` bersama Keycloak saja, dan firewall host hanya membuka 443 Caddy.
- Rahasia: KV OpenBao `OTP_META_KV_PATH` (field `app_secret`, `verify_token`), dibaca relay saat start; policy `infra/openbao/policies/rs-otp-relay.hcl`.

## Variabel `rs-backend otp-relay` (production)

| Variabel | Nilai production | Catatan |
| --- | --- | --- |
| `DEPLOY_ENV` | `production` | |
| `OTP_SENDER` | `none` | Wajib di production; `static` dan kode tetap = gagal start |
| `OTP_INBOUND` | `meta_cloud_api` | Wajib di production; `simulator` = gagal start |
| `OTP_WEBHOOK_BIND` | mis. `0.0.0.0:8080` | Wajib bila `meta_cloud_api`, ditolak bila tidak; beda dari `OTP_RELAY_BIND` |
| `OTP_META_KV_PATH` | mis. `rs/otp-relay/meta-webhook` | Wajib bila `meta_cloud_api`, ditolak bila tidak |
| `OTP_RELAY_KV_PATH` | mis. `rs/otp-relay/relay` | Tidak berubah (`bearer`, `mac_key`, `mac_key_id`) |

Keycloak production: `factor-mode=reverse` (relay tidak lagi melayani kode keluar, rute `/otp/v1/challenges` 404).

## Runbook operator

### Syarat sebelum production

1. TD-769 selesai (penyimpanan tantangan bersama antarhost), atau hanya satu host Keycloak+relay yang aktif dan Caddy di kedua host meneruskan webhook ke relay host itu. Tanpa ini, pesan yang masuk lewat host lain tidak menemukan tantangannya.
2. Domain dan host webhook ditetapkan (domain production `[TIDAK DIKETAHUI]`), sertifikat TLS sah aktif di Caddy (Meta tidak menerima sertifikat swatanda tangan).
3. Checklist deploy (TD-159) memuat `OTP_SENDER=none`, `OTP_INBOUND=meta_cloud_api`, Keycloak `factor-mode=reverse`.
4. Snippet divalidasi `caddy adapt` di Caddyfile host final.

### Pemasangan pertama

1. Terapkan policy `rs-otp-relay.hcl` ke identitas relay (skrip deploy bastion, Control Group).
2. Jalankan bersama owner, di terminal bastion: `sh infra/otp-relay/meta-webhook-rahasia.sh secret rs/otp-relay/meta-webhook`. Owner menempel App Secret saat diminta (tidak tampil). Skrip menampilkan verify token sekali; owner menyalinnya ke Meta (instruksi owner langkah 4).
3. Restart kontainer otp-relay. Log start harus tanpa `challenge_relay_setup_failed`; bila ada, `stage` menyebut bagian yang gagal (`meta_webhook` = field kosong, App Secret > 256 byte, atau verify token < 32 karakter; `openbao` = path/policy; `webhook_bind` = port).
4. Owner menyimpan Callback URL dan Verify token di Meta (Meta memverifikasi saat menyimpan). Security log harus memuat `mfa_reverse_webhook` dengan `outcome=subscribe_ok`.
5. Uji ujung ke ujung dengan akun uji: login, tekan "Kirim lewat WhatsApp", kirim. Security log: `mfa_reverse_inbound` `outcome=verified` (sumber `provider`).

### Rotasi App Secret

App Secret hanya dapat di-reset manual di App Dashboard (Basic Settings). Urutan: owner reset di Meta, lalu langsung jalankan skrip (langkah 2 di atas), restart relay, dan owner memperbarui verify token di dashboard (skrip selalu membuat verify token baru). Selama jeda, `POST` dijawab 401 dan Meta mencoba ulang; pesan yang tertunda lebih dari 5 menit diabaikan (`stale`), pengguna menekan "Buat kode baru".

### Pemantauan dan peringatan (usulan; aturan Loki belum ada, KEPUTUSAN-80)

| Sinyal (security log) | Arti | Tindakan |
| --- | --- | --- |
| `mfa_reverse_webhook` `outcome=unauthorized` > 20 per 10 menit | App Secret di KV tidak sama dengan Meta (sesudah reset), atau ada pihak lain memanggil URL | Cocokkan App Secret; bila tidak ada rotasi, perlakukan sebagai insiden |
| `mfa_reverse_challenge` `issued` ≥ 5 dalam 15 menit tanpa satu pun `mfa_reverse_inbound` | Langganan webhook hilang, aplikasi Meta kembali ke Dev mode, Caddy salah rute, atau relay host lain (lihat syarat 1) | Periksa Meta App Dashboard > WhatsApp > Configuration dan rute Caddy |
| `mfa_reverse_webhook` `outcome=too_large`, `body_timeout`, atau `rate_limited` berulang | Banjir, payload besar, badan lambat, atau kiriman Meta melebihi 600 per menit (`rate_limited` hanya dihitung untuk kiriman bertanda tangan sah) | Periksa sumber di log akses Caddy (tanpa query dan badan) |
| `mfa_reverse_webhook` `outcome=subscribe_failed` | Verify token di Meta tidak sama, atau pemindaian | Ulangi langkah verifikasi |
| Healthcheck kontainer (kedua port) gagal | Relay mati | Restart; periksa `challenge_relay_setup_failed` |

## Lokal

`docker compose -f infra/local/compose.yaml -f infra/local/compose.meta-webhook.yaml --profile otp up -d --wait` menjalankan relay mode Meta dengan rahasia **sintetis** dan Caddy di `127.0.0.1:${WA_WEBHOOK_PORT:-18089}`. Bawaan `compose.yaml` tetap simulator.

## Instruksi owner (siap kirim; tanpa rahasia)

> **Menyiapkan webhook WhatsApp untuk verifikasi masuk Ruang Sehat**
>
> Yang Bapak siapkan di Meta. Jangan kirim App Secret atau Verify token lewat Telegram, WhatsApp, atau email.
>
> 1. Buka Meta App Dashboard (developers.facebook.com/apps), pilih aplikasi yang memuat produk WhatsApp dan nomor bisnis Ruang Sehat yang sudah dipindah ke Cloud API.
> 2. Cari **App Secret** di halaman Basic Settings aplikasi. Jangan salin ke chat. Siapkan saja untuk ditempel di langkah 3.
> 3. Bersama operator (tatap muka atau berbagi layar tanpa rekaman), tempel App Secret saat skrip di terminal server memintanya. Tulisan tidak akan tampil di layar. Sesudah itu terminal menampilkan **Verify token** satu kali.
> 4. Di Meta App Dashboard buka **WhatsApp > Configuration** (bila aplikasi memakai use case "Connect with customers through WhatsApp": **Use cases > Customize > Configuration**). Isi:
>    - **Callback URL**: `https://<host webhook yang akan kami kirim>/v1/webhooks/whatsapp/inbound`
>    - **Verify token**: tempel Verify token dari terminal di langkah 3.
>
>    Lalu tekan tombol untuk memverifikasi dan menyimpan. Bila berhasil, Meta menyimpan pengaturan dan menampilkan daftar bidang yang dapat dilanggani.
> 5. Langganan (Subscribe) bidang **messages**. Bidang lain tidak perlu.
> 6. Pastikan aplikasi dalam mode **Live** (bukan Development); sebagian webhook tidak dikirim di mode Development.
> 7. Kabari kami di Telegram cukup dengan "sudah", tanpa mengirim nilai apa pun. Kami cek dari sisi server bahwa verifikasi berhasil, lalu uji masuk dengan akun uji.
>
> Bila suatu saat App Secret di-reset di Meta, kabari kami sebelum atau segera sesudahnya, karena verifikasi masuk berhenti sampai nilai baru dipasang di server.

# otp-relay: kode keluar lewat WABLAS (demo dan staging)

A32-T10, KEPUTUSAN-4010 s.d. 4013 `[USER]` (2026-12-31); sumber API `[SRC-1992]` (https://smg.wablas.com/documentation/api#send-message-otp) ditambah uji langsung owner 2026-12-31. Adaptor: `crates/otp-relay/src/wablas.rs`.

- **Hanya `local` dan staging.** `OTP_SENDER=wablas` dengan `DEPLOY_ENV=production` = relay gagal start (lapis 1; `WablasSender::new` juga hanya menerima `DemoEnv`). Production tetap `OTP_SENDER=none` sampai owner memutuskan lain.
- **Kode keluar (*forward OTP*):** relay membangkitkan kode 6 karakter (CSPRNG, alfabet 31 simbol ADR-032 butir 5), mengirim teks berisi kode ke WABLAS, dan Keycloak memverifikasi lewat MAC seperti biasa (`sender_mode=whatsapp`). Webhook WABLAS tidak dipakai (tanpa tanda tangan terdokumentasi).
- **Nomor pengirim:** nomor WhatsApp khusus OTP yang ditautkan ke WABLAS lewat pindai QR (KEPUTUSAN-4011). WABLAS bukan API resmi Meta; nomor dapat diblokir WhatsApp.
- **Permintaan:** `POST <OTP_WABLAS_BASE_URL>/api/send-message`, header `Authorization: TOKEN.SECRET_KEY` (tidak pernah di query string), form `phone` (62..., tanpa `+`), `message`, `flag=instant`. Satu koneksi per kode, tanpa coba ulang, sambung TCP ≤ 2 detik, total ≤ 5 detik.
- **Sukses** = HTTP 2xx dengan `"status": true` (pesan masuk antrean WABLAS, `pending`; bukan bukti terkirim). Jawaban WABLAS memantulkan nomor lengkap dan teks pesan berisi kode, jadi badan jawaban tidak pernah dicatat.
- **Teks pesan (DRAF, TD-2881):** "Kode masuk Ruang Sehat: XXXXXX. Berlaku 5 menit. Jangan berikan kode ini kepada siapa pun, termasuk petugas Ruang Sehat."

## Variabel `rs-backend otp-relay` (mode WABLAS)

| Variabel | Nilai | Catatan |
| --- | --- | --- |
| `OTP_SENDER` | `wablas` | Hanya `DEPLOY_ENV=local`/`staging` |
| `OTP_WABLAS_BASE_URL` | bawaan `https://smg.wablas.com` | Staging: hanya `https://<...>.wablas.com` port 443; host lain (tiruan) hanya `local` |
| `OTP_RELAY_WABLAS_KV_PATH` | bawaan `ruang-sehat/otp-relay-wablas` | Entri KV v2 (mount `OTP_RELAY_KV_MOUNT`, bawaan `secret`), field `token` dan `secret_key`. Terpisah dari `OTP_RELAY_KV_PATH`, yang ditimpa penyemai demo setiap start |
| `OTP_WABLAS_CA_FILE` | bawaan `/etc/ssl/certs/ca-certificates.crt` | Bundel CA untuk TLS ke WABLAS |
| `OTP_STATIC_CODE`, `OTP_STATIC_CODE_KV_PATH` | tidak diset | Ada bersama `wablas` = gagal start |
| `OPENBAO_ADDR`, `OPENBAO_TOKEN` | tidak berubah | Token relay hanya-baca; policy demo/staging wajib memberi `read` pada `secret/data/<OTP_RELAY_WABLAS_KV_PATH>` |

Variabel `OTP_WABLAS_*`/`OTP_RELAY_WABLAS_KV_PATH` tanpa `OTP_SENDER=wablas` = gagal start. Keycloak: `factor-mode=outbound` (bawaan bila tidak diset); tidak ada perubahan realm.

## Menyimpan token dan secret key (operator menjalankan sendiri; nilai asli tidak pernah masuk repo, chat, atau `.env`)

Staging/demo dengan OpenBao bersesi `bao` yang berhak menulis:

```sh
export BAO_ADDR=https://<openbao>   # sesi bao sudah login
sh infra/otp-relay/wablas-rahasia.sh secret ruang-sehat/otp-relay-wablas
# restart kontainer otp-relay
```

Lokal (OpenBao dev in-memory; ulangi setiap OpenBao di-restart), lihat `infra/local/compose.wablas.yaml`:

```sh
cargo build -p rs-backend --bin rs-backend
docker compose -f infra/local/compose.yaml -f infra/local/compose.wablas.yaml up -d --wait openbao
set -a; . infra/local/.env; set +a; export BAO_TOKEN="$BAO_DEV_ROOT_TOKEN"
docker compose -f infra/local/compose.yaml -f infra/local/compose.wablas.yaml exec -it -e BAO_TOKEN openbao \
  sh /opt/rs/wablas-rahasia.sh secret ruang-sehat/otp-relay-wablas
docker compose -f infra/local/compose.yaml -f infra/local/compose.wablas.yaml --profile otp up -d --wait
```

Skrip meminta token dan secret key tanpa menampilkannya. Rotasi: ganti di dasbor WABLAS, jalankan skrip lagi, restart relay.

## Pemantauan (app log relay, `provider=wablas`)

| Log | `reason` | Tindakan operator |
| --- | --- | --- |
| `otp_sender_failed` | `device_disconnected` | Buka dasbor WABLAS, pindai ulang kode QR nomor OTP |
| `otp_sender_failed` | `quota` | Isi ulang kuota WABLAS |
| `otp_sender_failed` | `credentials` | Token/secret key salah, perangkat kedaluwarsa, atau paket tidak mendukung: periksa dasbor, simpan ulang lewat skrip |
| `otp_sender_failed` | `ip_denied` | Daftarkan IP keluar server di WABLAS |
| `otp_sender_failed` | `throttled` | Batas WABLAS (bawaan 200 permintaan per kredensial per menit `[SRC-1992]`) |
| `otp_sender_failed` | `phone_invalid` | Nomor ditolak WABLAS (Keycloak menampilkan kode tidak dapat dikirim ke nomor itu); satu-satunya kelas permanen |
| `otp_sender_failed` | `timeout`, `unavailable`, `tls`, `server_error`, `invalid_response`, `rejected` | Gangguan jaringan/WABLAS; bila berulang periksa status WABLAS dan `OTP_WABLAS_BASE_URL` |
| `challenge_relay_setup_failed` | `stage=wablas_sender` / `openbao` | Field KV kosong, kredensial memuat spasi, CA tidak terbaca, atau path/policy KV salah |

Kegagalan selain `phone_invalid` dijawab 503 ke Keycloak ("Kode belum dapat dikirim, coba lagi"), tanpa jalan pintas melewati faktor kedua.
