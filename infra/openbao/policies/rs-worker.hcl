# infra/openbao/policies/rs-worker.hcl: policy identitas OpenBao proses `rs-backend worker` (ADR-025 butir 7,
# ADR-030 butir 1 dan langkah 3, KEPUTUSAN-79, KEPUTUSAN-305).
#
# Hanya baca rahasia klien Keycloak `manage-users` worker IdP per realm (KV v2 mount `secret`, field
# `client_secret`; path = IDP_WORKER_KV_PATH_<REALM>). Tidak ada hak tulis, daftar, hapus, atau metadata:
# rotasi rahasia dilakukan operator lewat skrip deploy, bukan proses ini.
#
# Realm `korporat` (CR-026), `pasien` (F1-T50/F1-T51, KEPUTUSAN-495), dan `admin` (ADR-030 "Perubahan implementasi"
# langkah 5, US-208 TD-102: undangan dan penonaktifan admin dari backoffice), dan `nakes` (US-202 bagian B1,
# KEPUTUSAN-1741: pendaftaran mandiri tenaga kesehatan), dengan pola path yang sama.
#
# Policy `rs-api.hcl` TIDAK boleh memuat path ini (diuji apps/rs-backend/tests/identity_idp_openbao_policy.rs).
# Penerapan ke OpenBao staging/production lewat skrip deploy bastion (ADR-021, ADR-025); belum diotomatiskan di
# repo ini `[TIDAK DIKETAHUI]` nama metode auth identitas proses (AppRole/token per host, KEPUTUSAN-79).

path "secret/data/rs/keycloak/korporat/idp-worker" {
  capabilities = ["read"]
}

path "secret/data/rs/keycloak/pasien/idp-worker" {
  capabilities = ["read"]
}

path "secret/data/rs/keycloak/admin/idp-worker" {
  capabilities = ["read"]
}

path "secret/data/rs/keycloak/nakes/idp-worker" {
  capabilities = ["read"]
}

# Kunci IAM SES KHUSUS worker untuk email aplikasi "Anda sudah punya akun" (F1-T50, review keamanan S3;
# `NOTICE_SES_CREDENTIALS_KV_PATH`, field `access_key_id` dan `secret_access_key`). Entri sengaja terpisah dari
# `ruang-sehat/ses/email-relay` (relay email Keycloak): kompromi worker tidak membuka kunci relay, dan sebaliknya.
# Hanya baca; rotasi lewat skrip deploy.
path "secret/data/rs/ses/notice-worker" {
  capabilities = ["read"]
}

# Kredensial kotak surat SMTP KHUSUS worker untuk email aplikasi bila `EMAIL_PROVIDER=smtp` (CR-059, usulan amandemen
# ADR-026; `NOTICE_SMTP_CREDENTIALS_KV_PATH`, field `username` dan `password`). Terpisah dari entri relay
# `ruang-sehat/smtp/email-relay` (`SMTP_CREDENTIALS_KV_PATH`, dibaca identitas proses `email-relay` per host, policy
# di skrip deploy) dengan alasan yang sama seperti SES. Hanya baca; rotasi lewat skrip deploy.
path "secret/data/rs/smtp/notice-worker" {
  capabilities = ["read"]
}

# CR-048 B48-T5 (ADR-032 butir 12 bagian 1, KEPUTUSAN-1351): worker IdP membuka nomor WhatsApp penyangga
# pendaftaran (`app.idp_phone_pending`) saat `idp_create_user` lalu menulisnya ke atribut `rs_wa_phone_pending`.
# Worker HANYA `decrypt` kunci `idp-phone`; `encrypt` milik `rs-api.hcl`. Context = ID niat, jadi ciphertext yang
# dipindah ke baris niat lain tidak terbuka. Pengecualian ADR-013 menunggu review keamanan gate (TD-461).
path "transit/decrypt/idp-phone" {
  capabilities = ["update"]
}
