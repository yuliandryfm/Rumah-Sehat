#!/bin/sh
# Menulis App Secret aplikasi Meta dan verify token baru ke KV OpenBao untuk webhook WhatsApp Cloud API relay OTP
# (TD-785, ADR-037 butir 8a). USULAN: belum dijalankan di lingkungan mana pun.
#
# Dijalankan operator di bastion dengan sesi `bao` yang sudah login (MFA, ADR-025 butir 7) dan berhak menulis path ini.
# Identitas proses relay hanya punya `read` (infra/openbao/policies/rs-otp-relay.hcl).
#
#   BAO_ADDR=https://<openbao> sh infra/otp-relay/meta-webhook-rahasia.sh secret rs/otp-relay/meta-webhook
#
# - App Secret diketik/ditempel di terminal tanpa ditampilkan (bukan argumen perintah, bukan variabel lingkungan,
#   tidak masuk riwayat shell), ditulis ke berkas sementara ber-umask 077 di /dev/shm (tmpfs; wajib ada, tidak pernah /tmp), lalu dihapus.
# - Verify token dibangkitkan di sini (64 heksadesimal dari `openssl rand`) dan ditampilkan SEKALI di terminal ini untuk
#   ditempel owner ke kolom "Verify token" di Meta App Dashboard. Jangan dikirim lewat chat atau Telegram.
# - Bentuk `field=@berkas` dipakai juga layanan `otp-relay-openbao` di infra/local/compose.yaml.
# Sesudah berhasil: restart kontainer otp-relay (skrip deploy) supaya rahasia baru dibaca saat start.
set -eu

MOUNT="${1:?pakai: meta-webhook-rahasia.sh <mount KV, mis. secret> <path, mis. rs/otp-relay/meta-webhook>}"
KV_PATH="${2:?pakai: meta-webhook-rahasia.sh <mount KV> <path>}"
command -v bao >/dev/null 2>&1 || { echo "perintah bao tidak ada" >&2; exit 1; }
command -v openssl >/dev/null 2>&1 || { echo "perintah openssl tidak ada" >&2; exit 1; }
[ -t 0 ] || { echo "jalankan di terminal interaktif" >&2; exit 1; }

umask 077
# Hanya tmpfs (memori): App Secret tidak boleh menyentuh disk. Tanpa /dev/shm skrip berhenti (tidak jatuh ke /tmp).
[ -d /dev/shm ] && [ -w /dev/shm ] || { echo "/dev/shm tidak tersedia, tidak ada yang ditulis" >&2; exit 1; }
DIR="$(mktemp -d /dev/shm/rs-meta.XXXXXX)"
trap 'stty echo 2>/dev/null || true; rm -rf "$DIR"' EXIT INT TERM

printf 'Tempel App Secret dari Meta (tidak ditampilkan), lalu Enter: ' >&2
stty -echo
IFS= read -r SECRET_INPUT
stty echo
printf '\n' >&2
[ -n "$SECRET_INPUT" ] || { echo "App Secret kosong, tidak ada yang ditulis" >&2; exit 1; }
[ "${#SECRET_INPUT}" -le 256 ] || { echo "App Secret terlalu panjang, tidak ada yang ditulis" >&2; exit 1; }
printf '%s' "$SECRET_INPUT" >"$DIR/app_secret"
SECRET_INPUT=
openssl rand -hex 32 | tr -d '\n' >"$DIR/verify_token"

bao kv put -mount="$MOUNT" "$KV_PATH" app_secret=@"$DIR/app_secret" verify_token=@"$DIR/verify_token" >/dev/null

echo "Tersimpan di KV $MOUNT/$KV_PATH (field app_secret dan verify_token)." >&2
echo "Verify token untuk Meta App Dashboard > WhatsApp > Configuration (ditampilkan sekali; jangan kirim lewat chat):" >&2
cat "$DIR/verify_token" >&2
printf '\n' >&2
echo "Langkah berikutnya: restart otp-relay, lalu owner menyimpan Callback URL dan Verify token di Meta App Dashboard." >&2
