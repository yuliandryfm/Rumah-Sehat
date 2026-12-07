# OpenBao: policy dan kunci

Policy identitas proses ada di `policies/`. `rs-api.hcl` untuk `rs-backend api`, `rs-worker.hcl` untuk `rs-backend worker` (ADR-025 butir 7, KEPUTUSAN-79). Pemisahan haknya diuji di `apps/rs-backend/tests/identity_idp_openbao_policy.rs` terhadap OpenBao dev sungguhan.

## Kunci Transit

| Kunci | Jenis | Dipakai | Hak |
| --- | --- | --- | --- |
| `rs-dek-kek` | `aes256-gcm96` | KEK amplop DEK (ADR-013, skema fisik §7.3) | api: `datakey/plaintext`, `decrypt` |
| `idp-phone` | `aes256-gcm96`, `derived=true` | Enkripsi langsung nomor WhatsApp di `app.idp_phone_pending`, dengan context = ID niat (CR-048 B48-T5, KEPUTUSAN-1351). Pengecualian ADR-013, menunggu review keamanan gate (TD-461) | api: hanya `encrypt`; worker: hanya `decrypt` |

Proses `api` memeriksa kedua kunci saat start. Kalau salah satu tidak ada, start gagal dengan `api_setup_failed` beserta nama bagiannya (`openbao_transit_probe` atau `openbao_phone_transit_probe`).

## Lokal (`infra/local/compose.yaml`)

`docker compose -f infra/local/compose.yaml up` menjalankan layanan sekali-jalan `openbao-siapkan`. Layanan ini menyalakan mount `transit` dan membuat `rs-dek-kek` serta `idp-phone` (`derived=true`) kalau belum ada. OpenBao lokal berjalan dalam mode dev (in-memory), jadi isinya hilang setiap kali OpenBao di-restart; jalankan `up` lagi. Kunci blind index NIK dan rahasia lain tetap dibuat manual (lihat `.env.example`).

Membuat kunci secara manual di OpenBao lain:

```sh
bao secrets enable transit
bao write -f transit/keys/rs-dek-kek type=aes256-gcm96
bao write -f transit/keys/idp-phone type=aes256-gcm96 derived=true
```

## Staging dan production

Pembuatan kunci dan penerapan policy dilakukan lewat skrip deploy bastion (ADR-021, ADR-025). Untuk `idp-phone`, langkah ini belum diotomatiskan (TD-464).
