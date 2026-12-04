#!/bin/sh
# Penyiapan bahan otp-relay lokal (TD-200, ADR-032 butir 3, KEPUTUSAN-866). Dijalankan layanan compose
# `otp-relay-siapkan` (image postgres yang sama dengan compose, sebagai root) setiap `up`.
#
# Membuat, hanya di volume Docker (tidak pernah di repositori; `down -v` menghapusnya):
#   /keluar/keycloak: ca.pem (CA lokal), relay-token (token pembawa), mac-key (K_host 32 byte base64), mac-key-id
#                     dibaca Keycloak (uid 1000) dan layanan penyemai OpenBao (uid 1000)
#   /keluar/relay:    otp-relay.pem, otp-relay.key (sertifikat server SAN DNS:otp-relay) dibaca relay (uid 999)
# Pola sama dengan CA uji scripts/keycloak-check.sh mode ephemeral: EC P-256, kunci CA dibuang sesudah menandatangani
# (CA tidak dapat menerbitkan sertifikat lain). Bahan yang masih berlaku lebih dari 1 hari dipakai ulang supaya
# restart tidak mengganti rahasia yang sudah dipegang proses yang berjalan; selain itu semuanya dibuat ulang bersama.
# Nilai rahasia tidak pernah dicetak.
set -eu

KC=/keluar/keycloak
RL=/keluar/relay
UID_KC=1000
UID_RELAY=999

lengkap() {
  for f in "$KC/ca.pem" "$KC/relay-token" "$KC/mac-key" "$KC/mac-key-id" "$RL/otp-relay.pem" "$RL/otp-relay.key"; do
    [ -s "$f" ] || return 1
  done
  openssl x509 -checkend 86400 -noout -in "$RL/otp-relay.pem" >/dev/null 2>&1 &&
    openssl verify -CAfile "$KC/ca.pem" "$RL/otp-relay.pem" >/dev/null 2>&1
}

if lengkap; then
  echo "otp-relay-siapkan: bahan lokal sudah ada dan berlaku"
  exit 0
fi

umask 077
KERJA="$(mktemp -d)"
trap 'rm -rf "$KERJA"' EXIT
cd "$KERJA"

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ca.key -out ca.pem -days 30 \
  -subj /CN=rs-lokal-otp-relay-ca -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign \
  >/dev/null 2>&1
printf 'subjectAltName=DNS:otp-relay\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n' >relay.ext
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout otp-relay.key -out relay.csr -subj /CN=otp-relay-lokal \
  >/dev/null 2>&1
openssl x509 -req -in relay.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out otp-relay.pem -days 30 -extfile relay.ext \
  >/dev/null 2>&1
rm -f ca.key relay.csr ca.srl
# Token pembawa 64 heksadesimal (>= 32 karakter ASCII tampak, otp_relay::MIN_BEARER_LEN dan WaOtpSettings);
# K_host 32 byte base64 standar (otp_relay::MacKey, WaOtpSettings.MAC_KEY_LEN).
openssl rand -hex 32 | tr -d '\n' >relay-token
openssl rand -base64 32 | tr -d '\n' >mac-key
printf 'lokal-1' >mac-key-id

mkdir -p "$KC" "$RL"
rm -f "$KC"/* "$RL"/*
install -m 0444 -o "$UID_KC" -g "$UID_KC" ca.pem "$KC/ca.pem"
install -m 0400 -o "$UID_KC" -g "$UID_KC" relay-token "$KC/relay-token"
install -m 0400 -o "$UID_KC" -g "$UID_KC" mac-key "$KC/mac-key"
install -m 0444 -o "$UID_KC" -g "$UID_KC" mac-key-id "$KC/mac-key-id"
install -m 0444 -o "$UID_RELAY" -g "$UID_RELAY" otp-relay.pem "$RL/otp-relay.pem"
install -m 0400 -o "$UID_RELAY" -g "$UID_RELAY" otp-relay.key "$RL/otp-relay.key"
chmod 0755 "$KC" "$RL"
echo "otp-relay-siapkan: CA lokal, sertifikat otp-relay, token pembawa, dan K_host dibuat (berlaku 30 hari)"
