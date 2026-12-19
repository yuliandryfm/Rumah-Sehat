# infra/openbao/policies/rs-otp-relay.hcl: policy identitas OpenBao proses `rs-backend otp-relay` (ADR-025 butir 7,
# KEPUTUSAN-79; ADR-032 butir 3, KEPUTUSAN-757 syarat d; ADR-037 butir 8a, TD-785). Usulan, belum diterapkan ke
# OpenBao staging/production mana pun (penerapan lewat skrip deploy bastion, ADR-021/ADR-025).
#
# Isi = kebutuhan `OtpRelayConfig` (apps/rs-backend/src/config.rs) di production, KV v2 mount `secret`:
# - `OTP_RELAY_KV_PATH` (diusulkan `rs/otp-relay/relay`): field `bearer`, `mac_key`, `mac_key_id`. Keycloak memegang
#   salinan `bearer` dan `mac_key` lewat jalurnya sendiri (bukan policy ini).
# - `OTP_META_KV_PATH` (diusulkan `rs/otp-relay/meta-webhook`): field `app_secret` (App Secret aplikasi Meta) dan
#   `verify_token` (string verifikasi langganan webhook), ditulis operator dengan infra/otp-relay/meta-webhook-rahasia.sh.
# Hanya `read`: tidak ada tulis, daftar, hapus, atau metadata; rotasi lewat operator.
#
# SENGAJA TIDAK ADA: path kode tetap (`OTP_STATIC_CODE_KV_PATH`; kode tetap tidak pernah di production, ADR-032
# butir 4, TD-159 syarat 4), Transit, dan rahasia proses lain. Path staging berbeda dan memakai identitas staging.

path "secret/data/rs/otp-relay/relay" {
  capabilities = ["read"]
}

path "secret/data/rs/otp-relay/meta-webhook" {
  capabilities = ["read"]
}
