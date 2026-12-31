#!/bin/sh
# Menulis token dan secret key perangkat WABLAS ke KV OpenBao untuk pengirim kode keluar relay OTP (A32-T10,
# KEPUTUSAN-4010 s.d. 4013; hanya demo dan staging, production tetap OTP_SENDER=none).
#
# Dijalankan operator dengan sesi `bao` yang berhak menulis path ini (BAO_ADDR dan BAO_TOKEN sudah di lingkungan).
# Identitas proses relay hanya punya `read`.
#
#   sh infra/otp-relay/wablas-rahasia.sh secret ruang-sehat/otp-relay-wablas
#
# - Token dan secret key diketik/ditempel tanpa ditampilkan (bukan argumen perintah, bukan variabel lingkungan, tidak
#   masuk riwayat shell), ditulis ke berkas sementara ber-umask 077 di /dev/shm (tmpfs; wajib ada), lalu dihapus.
# - Path ini TERPISAH dari OTP_RELAY_KV_PATH (`ruang-sehat/otp-relay`), yang ditimpa penyemai demo setiap start.
# Sesudah berhasil: restart kontainer otp-relay supaya kredensial dibaca saat start.
set -eu

MOUNT="${1:?pakai: wablas-rahasia.sh <mount KV, mis. secret> <path, mis. ruang-sehat/otp-relay-wablas>}"
KV_PATH="${2:?pakai: wablas-rahasia.sh <mount KV> <path>}"
command -v bao >/dev/null 2>&1 || { echo "perintah bao tidak ada" >&2; exit 1; }
[ -t 0 ] || { echo "jalankan di terminal interaktif" >&2; exit 1; }

umask 077
[ -d /dev/shm ] && [ -w /dev/shm ] || { echo "/dev/shm tidak tersedia, tidak ada yang ditulis" >&2; exit 1; }
DIR="$(mktemp -d /dev/shm/rs-wablas.XXXXXX)"
trap 'stty echo 2>/dev/null || true; rm -rf "$DIR"' EXIT INT TERM

baca() {
  printf '%s (tidak ditampilkan), lalu Enter: ' "$1" >&2
  stty -echo
  IFS= read -r NILAI
  stty echo
  printf '\n' >&2
  [ -n "$NILAI" ] || { echo "$1 kosong, tidak ada yang ditulis" >&2; exit 1; }
  [ "${#NILAI}" -le 256 ] || { echo "$1 terlalu panjang, tidak ada yang ditulis" >&2; exit 1; }
  case "$NILAI" in *[!!-~]*) echo "$1 memuat spasi atau karakter tidak sah, tidak ada yang ditulis" >&2; exit 1 ;; esac
  printf '%s' "$NILAI" >"$DIR/$2"
  NILAI=
}

baca "Token perangkat WABLAS" token
baca "Secret key WABLAS" secret_key

bao kv put -mount="$MOUNT" "$KV_PATH" token=@"$DIR/token" secret_key=@"$DIR/secret_key" >/dev/null
echo "Tersimpan di KV $MOUNT/$KV_PATH (field token dan secret_key). Restart otp-relay." >&2
