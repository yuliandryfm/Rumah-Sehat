#!/usr/bin/env bash
# scripts/e2e-korporat.sh: uji ujung ke ujung CR-021 Fase 1 (F1-T110) di peramban sungguhan (Playwright).
#
# Modul kritis T1 (autentikasi realm korporat, isolasi tenant, audit). Dasar: docs/07-phase-plan.md F1-T110,
# docs/fase-1-qa-cr021.md §5 (E2E-1 s.d. E2E-8), KEPUTUSAN-816 s.d. KEPUTUSAN-821; bagian 2 (kode WhatsApp, penjaga
# penerapan realm, email aktivasi): KEPUTUSAN-970 s.d. KEPUTUSAN-973; pemulihan akses HR web (A32-T15 P10/P11,
# web/e2e/korporat-pemulihan.spec.ts): KEPUTUSAN-1260 s.d. KEPUTUSAN-1263. Pasien dengan kode WhatsApp (CR-048 P2,
# web/e2e/pasien-wa.spec.ts): daftar lewat API dengan nomor, aktivasi, login PKCE klien `rs-pasien-mobile`, profil,
# logout, token ditolak, audit; worker IdP juga melayani realm `pasien` dan membuka penyangga nomor (KEPUTUSAN-1353).
#
# Pakai (dari akar repo; butuh docker, cargo, pnpm, python3, psql, openssl, curl, node, flock):
#   bash scripts/e2e-korporat.sh [argumen playwright...]
#   E2E_LEWATI_BUILD=1 bash scripts/e2e-korporat.sh   # pakai build Next.js dan rs-backend yang sudah ada
#   E2E_SIMPAN_LOG=<dir>        # salin log proses (tanpa cuplikan halaman) sebelum direktori kerja dihapus
#   E2E_SIMPAN_CUPLIKAN=<dir>   # salin cuplikan halaman yang gagal (dapat memuat rahasia uji; debugging lokal saja)
#   E2E_WA_MODE=reverse         # faktor WhatsApp mode reverse (ADR-037, CR-062): Keycloak factor-mode=reverse, pesan
#                               # masuk lewat simulator otp-relay; bawaan outbound (kode tetap). Spesifikasi
#                               # korporat-wa-reverse.spec.ts hanya berjalan di mode ini.
# Perbaikan review F1-T110 (KEPUTUSAN-974..979): penanda db-ephemeral wajib, rahasia tidak pernah di argumen proses,
# kode tetap otp-relay selalu memuat huruf, cuplikan halaman tidak disalin bawaan.
#
# Lingkungan sekali pakai, semuanya di 127.0.0.1 dengan port acak dan rahasia acak per run (pola
# scripts/keycloak-check.sh mode ephemeral; image dipin satu kali di infra/local/compose.yaml dan
# infra/keycloak/Dockerfile). Bukan stack compose yang sedang berjalan, supaya run paralel dari worktree lain tidak
# bentrok port atau data (KEPUTUSAN-820):
#   - PostgreSQL aplikasi + audit dari scripts/db-ephemeral.sh (skrip ini memanggil dirinya lewat db-ephemeral);
#   - satu kontainer pemilik namespace jaringan berisi PostgreSQL Keycloak, Keycloak kustom (start --optimized),
#     realm sebagai kode (penjaga pra-impor -> keycloak-config-cli -> pasca-impor, TD-226; realm korporat tertutup
#     selama impor dan hanya dibuka pasca-impor yang lulus), OpenBao dev, Valkey, SeaweedFS, relay email ADR-026
#     sungguhan, tiruan SES HTTPS yang menulis email ke direktori kerja, dan otp-relay pengirim `static` (kode WhatsApp
#     realm korporat, TD-200/TD-189; kode tetap acak per run, tidak dicetak; pola keycloak-check.sh ephemeral);
#   - proses rs-backend `api`, `worker` (worker IdP + pengambil event Keycloak), `audit-relay` di host;
#   - server standalone Next.js `web/korporat`, `web/backoffice`, `web/situs` di host (build produksi); host korporat
#     di belakang Caddy dengan snippet rute pendaftaran publik dan rute pemulihan akses publik production;
#   - flag CORPORATE_RECOVERY_ENABLED=true HANYA untuk proses `api` (pengajuan dan alur petugas pemulihan akses HR);
#     `worker` tetap bawaan mati, jadi tidak ada eksekusi, email pemulihan, atau job IdP pemulihan (milik A32-T14/T16);
#     tautan "Tidak dapat masuk?" tema Keycloak korporat diisi lewat RS_KC_KORPORAT_BANTUAN_AKSES_URL (P11);
#   - peramban Chromium dari image resmi Playwright yang sama versinya dengan @playwright/test (KEPUTUSAN-819);
#     test berjalan di host dan tersambung lewat `connectOptions`.
# Sesudah Playwright: rantai audit diverifikasi `rs-backend audit-verify` sekali jalan (E2E-8).
# Data sintetis saja. Nilai rahasia tidak dicetak; semua kontainer dan direktori kerja dihapus saat keluar.
# Tidak dijalankan scripts/verify.sh (KEPUTUSAN-816): job manual/CI terpisah.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Database aplikasi dan audit sekali pakai: jalankan ulang skrip ini di dalam scripts/db-ephemeral.sh. Keberadaan
# RS_TEST_DB_APP_URL saja TIDAK cukup (review keamanan F1-T110 I-1, KEPUTUSAN-977): skrip ini mengubah password role
# dan menulis fixture, jadi URL database dari lingkungan pemanggil (mis. database dev) selalu dibuang. Penanda
# E2E_KORPORAT_DB_EPHEMERAL berisi PID proses luar; proses dalam hanya menerimanya bila induknya proses itu (exec
# mempertahankan PID, db-ephemeral.sh menjalankan perintah sebagai anak) dan induk itu menjalankan db-ephemeral.sh.
if [ -z "${E2E_KORPORAT_DB_EPHEMERAL:-}" ]; then
  unset RS_TEST_DB_APP_URL RS_TEST_DB_RELAY_URL RS_TEST_DB_PRIVACY_WORKER_URL RS_TEST_DB_OWNER_URL \
    RS_TEST_DB_AUDIT_WRITER_URL RS_TEST_DB_AUDIT_VERIFIER_URL RS_TEST_DB_AUDIT_READER_URL \
    RS_TEST_DB_AUDIT_TAMPER_URL AUDIT_DATABASE_URL
  export E2E_KORPORAT_DB_EPHEMERAL="$$"
  exec bash "$ROOT/scripts/db-ephemeral.sh" bash "$ROOT/scripts/e2e-korporat.sh" "$@"
fi
penanda_db_sah() {
  [ "$E2E_KORPORAT_DB_EPHEMERAL" = "$PPID" ] || return 1
  if [ -r "/proc/$PPID/cmdline" ]; then
    tr '\0' '\n' <"/proc/$PPID/cmdline" | grep -qx "$ROOT/scripts/db-ephemeral.sh" || return 1
  fi
  case "${RS_TEST_DB_APP_URL:-}" in *@127.0.0.1:*) ;; *) return 1 ;; esac
  case "${RS_TEST_DB_AUDIT_TAMPER_URL:-}" in *@127.0.0.1:*) ;; *) return 1 ;; esac
}
if ! penanda_db_sah; then
  echo "e2e-korporat: penanda database sekali pakai tidak sah; jalankan \`bash scripts/e2e-korporat.sh\` tanpa" \
    "E2E_KORPORAT_DB_EPHEMERAL di lingkungan" >&2
  exit 1
fi
unset E2E_KORPORAT_DB_EPHEMERAL

for alat in docker cargo pnpm python3 psql openssl curl node flock; do
  if ! command -v "$alat" >/dev/null 2>&1; then
    echo "e2e-korporat: $alat tidak ditemukan di PATH" >&2
    exit 1
  fi
done

COMPOSE_FILE="infra/local/compose.yaml"
E2E_WA_MODE="${E2E_WA_MODE:-outbound}"
case "$E2E_WA_MODE" in outbound | reverse) ;; *)
  echo "e2e-korporat: E2E_WA_MODE hanya outbound atau reverse" >&2
  exit 1
  ;;
esac
KERJA="$(mktemp -d)"
NS=""
KC=""
BAO=""
RELAY=""
OTP_RELAY=""
SES=""
PW=""
VK=""
S3C=""
CADDY=""
PIDS=""
# 1 sesudah pra-impor lulus, kosong lagi sesudah pasca-impor selesai (pola keycloak-check.sh, KEPUTUSAN-888).
PASCA_PERLU=""

penjaga_realm() { # penjaga_realm pra-impor | pasca-impor [--impor-gagal] (infra/keycloak/test/keycloak_deploy_guard.py)
  KC_CHECK_BASE_URL="$KC_URL" KC_CHECK_ADMIN_USER="$KC_ADMIN_USER" KC_CHECK_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD" \
    python3 -I -B "$ROOT/infra/keycloak/test/keycloak_deploy_guard.py" "$@"
}

bersihkan() {
  local p c
  # Terputus di antara pra-impor dan pasca-impor: periksa dan tutup tanpa pernah membuka, sebelum kontainer dihapus.
  if [ -n "$PASCA_PERLU" ]; then
    PASCA_PERLU=""
    penjaga_realm pasca-impor --impor-gagal >/dev/null 2>&1 || true
  fi
  for p in $PIDS; do kill "$p" 2>/dev/null || true; done
  for p in $PIDS; do wait "$p" 2>/dev/null || true; done
  for c in "$PW" "$CADDY" "$OTP_RELAY" "$RELAY" "$SES" "$VK" "$S3C" "$BAO" "$KC" "$NS"; do
    if [ -n "$c" ]; then docker rm -f "$c" >/dev/null 2>&1 || true; fi
  done
  if [ -n "${E2E_SIMPAN_LOG:-}" ] && [ -d "$KERJA/log" ]; then
    mkdir -p "$E2E_SIMPAN_LOG" && cp -r "$KERJA/log/." "$E2E_SIMPAN_LOG/" 2>/dev/null || true
  fi
  # Cuplikan aksesibilitas halaman yang gagal (error-context.md) dapat memuat kunci TOTP, kode pemulihan, atau NPWP
  # yang sedang tampil (review keamanan F1-T110 F-2): tidak pernah ikut E2E_SIMPAN_LOG. Hanya disalin bila diminta
  # tersendiri lewat E2E_SIMPAN_CUPLIKAN=<direktori> untuk debugging lokal; jangan dilampirkan ke laporan atau CI.
  if [ -n "${E2E_SIMPAN_CUPLIKAN:-}" ] && [ -d "$KERJA/hasil-playwright" ]; then
    mkdir -p "$E2E_SIMPAN_CUPLIKAN" && chmod 700 "$E2E_SIMPAN_CUPLIKAN" &&
      cp -r "$KERJA/hasil-playwright" "$E2E_SIMPAN_CUPLIKAN/" 2>/dev/null || true
    echo "e2e-korporat: cuplikan halaman disalin ke E2E_SIMPAN_CUPLIKAN (dapat memuat rahasia uji; hapus sesudah dipakai)" >&2
  fi
  rm -rf "$KERJA"
}
trap bersihkan EXIT
trap 'bersihkan; exit 130' INT
trap 'bersihkan; exit 143' TERM

acak() { python3 -c 'import secrets; print(secrets.token_urlsafe(32))'; }
acak_b64url32() { python3 -c 'import base64, secrets; print(base64.urlsafe_b64encode(secrets.token_bytes(32)).decode().rstrip("="))'; }
port_bebas() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()'; }
gagal() {
  echo "e2e-korporat GAGAL: $*" >&2
  exit 1
}

baca_image() { # baca_image <awalan repo>
  sed -n "s|^[[:space:]]*image:[[:space:]]*\($1:[^[:space:]]*@sha256:[0-9a-f]*\)[[:space:]]*$|\1|p" "$COMPOSE_FILE" | sed -n '1p'
}
IMG_PG="$(baca_image postgres)"
IMG_VALKEY="$(baca_image valkey/valkey)"
IMG_BAO="$(baca_image openbao/openbao)"
IMG_S3="$(baca_image chrislusf/seaweedfs)"
IMG_CLI="$(baca_image adorsys/keycloak-config-cli)"
IMG_KC_DASAR="$(sed -n 's|^FROM[[:space:]]\{1,\}\(quay\.io/keycloak/keycloak:[^[:space:]@]*@sha256:[0-9a-f]\{64\}\)[[:space:]]*$|\1|p' infra/keycloak/Dockerfile | sed -n '$p')"
# Image resmi Playwright, versi sama dengan @playwright/test di web/package.json (KEPUTUSAN-819, SRC-1622).
# Caddy versi 05-stack.md (2.11.9), digest indeks resmi Docker Hub (SRC-1623): host korporat memakai snippet rute
# pendaftaran publik yang sama dengan production (infra/caddy/snippets/korporat-pendaftaran-publik.caddy).
IMG_CADDY="caddy:2.11.9@sha256:4851e54a46b206517c574821bb5cc67f170d2156041e9fbc4c9193b45e84a75b"
IMG_PW="mcr.microsoft.com/playwright:v1.65.2-noble@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5"
for v in IMG_PG IMG_VALKEY IMG_BAO IMG_S3 IMG_CLI IMG_KC_DASAR; do
  [ -n "${!v}" ] || gagal "$v (tag@digest) tidak terbaca dari $COMPOSE_FILE atau infra/keycloak/Dockerfile"
done
PW_VERSI="$(node -p 'require("./web/node_modules/@playwright/test/package.json").version' 2>/dev/null || true)"
case "$IMG_PW" in *":v$PW_VERSI-"*) ;; *) gagal "versi @playwright/test ($PW_VERSI) tidak sama dengan image $IMG_PW" ;; esac

mkdir -p "$KERJA/log" "$KERJA/mail" "$KERJA/ses-json" "$KERJA/anchor" "$KERJA/pki"
chmod 777 "$KERJA/mail" "$KERJA/ses-json"

# ---------------------------------------------------------------- build
if [ -z "${E2E_LEWATI_BUILD:-}" ]; then
  echo "==> build rs-backend"
  cargo build --quiet --locked -p rs-backend --bin rs-backend || gagal "build rs-backend"
  echo "==> build web (korporat, backoffice, situs)"
  (cd web && pnpm install --frozen-lockfile >/dev/null && pnpm --filter @rs/korporat --filter @rs/backoffice --filter @rs/situs run build) \
    >"$KERJA/log/web-build.log" 2>&1 || { tail -n 40 "$KERJA/log/web-build.log" >&2; gagal "build web"; }
fi
BIN="${CARGO_TARGET_DIR:-$ROOT/target}/debug/rs-backend"
case "$BIN" in /*) ;; *) BIN="$ROOT/$BIN" ;; esac
[ -x "$BIN" ] || gagal "biner $BIN tidak ada"
for app in korporat backoffice situs; do
  [ -f "web/$app/.next/standalone/$app/server.js" ] || gagal "build standalone web/$app tidak ada (jalankan tanpa E2E_LEWATI_BUILD)"
done

# ---------------------------------------------------------------- port dan rahasia
API_PORT="$(port_bebas)"
KORPORAT_PORT="$(port_bebas)"
KORPORAT_NEXT_PORT="$(port_bebas)"
BACKOFFICE_PORT="$(port_bebas)"
SITUS_PORT="$(port_bebas)"
PW_PORT="$(port_bebas)"
KORPORAT_ORIGIN="http://127.0.0.1:$KORPORAT_PORT"
BACKOFFICE_ORIGIN="http://127.0.0.1:$BACKOFFICE_PORT"
SITUS_ORIGIN="http://127.0.0.1:$SITUS_PORT"
API_ORIGIN="http://127.0.0.1:$API_PORT"

KC_ADMIN_USER="admin-uji"
KC_ADMIN_PASSWORD="$(acak)"
BAO_TOKEN="$(acak)"
VALKEY_PASSWORD="$(acak)"
S3_ACCESS_KEY="e2e-akses-$(acak | tr -dc 'a-z0-9' | cut -c1-8)"
S3_SECRET_KEY="$(acak)"
KC_DB_PASSWORD="$(acak)"
SES_P12_PASSWORD="$(acak)"
# otp-relay dan autentikator rs-wa-otp-form (pola keycloak-check.sh ephemeral, KEPUTUSAN-793): token pembawa dan K_host
# sama di kedua sisi; kode tetap acak per run (pengirim static hanya dengan DEPLOY_ENV=local, ADR-032 butir 4).
KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN="$(acak)"
KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY="$(python3 -c 'import base64, secrets; print(base64.b64encode(secrets.token_bytes(32)).decode())')"
# Kode tetap selalu memuat sedikitnya satu huruf (review kode F1-T110 L2, KEPUTUSAN-978): kode murni angka dapat
# kebetulan muncul di isi audit (angka acak lain, cap waktu) sehingga pencarian E2E-8 gagal palsu.
OTP_STATIC_CODE="$(python3 -c '
import secrets, string
a = string.ascii_uppercase + string.digits
while True:
    k = "".join(secrets.choice(a) for _ in range(6))
    if any(c.isalpha() for c in k):
        print(k)
        break
')"
case "$OTP_STATIC_CODE" in *[A-Z]*) ;; *) gagal "kode tetap otp-relay tanpa huruf" ;; esac
OTP_RELAY_PORT=18444
export KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY OTP_STATIC_CODE
export KC_ADMIN_PASSWORD BAO_TOKEN VALKEY_PASSWORD S3_ACCESS_KEY S3_SECRET_KEY KC_DB_PASSWORD SES_P12_PASSWORD

export RS_KC_SMTP_HOST="email-relay" RS_KC_SMTP_PORT="2525" RS_KC_SMTP_FROM="noreply@uji.invalid"
export RS_KC_PASIEN_MOBILE_REDIRECT_URI="id.ruangsehat.pasien.dev:/oauth2redirect"
export RS_KC_NAKES_MOBILE_REDIRECT_URI="id.ruangsehat.nakes.dev:/oauth2redirect"
export RS_KC_BACKOFFICE_BFF_REDIRECT_URI="$BACKOFFICE_ORIGIN/auth/callback"
export RS_KC_PORTAL_BFF_REDIRECT_URI="http://127.0.0.1:1/auth/callback"
export RS_KC_KORPORAT_BFF_REDIRECT_URI="$KORPORAT_ORIGIN/auth/callback"
for v in RS_KC_BACKOFFICE_BFF_SECRET RS_KC_PORTAL_BFF_SECRET RS_KC_KORPORAT_BFF_SECRET RS_KC_EVENT_READER_PASIEN_SECRET \
  RS_KC_EVENT_READER_ADMIN_SECRET RS_KC_EVENT_READER_KORPORAT_SECRET RS_KC_ADMIN_MANAGER_SECRET \
  RS_KC_IDP_WORKER_KORPORAT_SECRET RS_KC_IDP_WORKER_PASIEN_SECRET RS_KC_IDP_WORKER_ADMIN_SECRET \
  RS_KC_EVENT_READER_NAKES_SECRET RS_KC_IDP_WORKER_NAKES_SECRET; do
  export "$v=$(acak)"
done
VAR_REALM="RS_KC_SMTP_HOST RS_KC_SMTP_PORT RS_KC_SMTP_FROM RS_KC_PASIEN_MOBILE_REDIRECT_URI RS_KC_NAKES_MOBILE_REDIRECT_URI \
RS_KC_BACKOFFICE_BFF_REDIRECT_URI RS_KC_BACKOFFICE_BFF_SECRET RS_KC_PORTAL_BFF_REDIRECT_URI RS_KC_PORTAL_BFF_SECRET \
RS_KC_KORPORAT_BFF_REDIRECT_URI RS_KC_KORPORAT_BFF_SECRET \
RS_KC_EVENT_READER_PASIEN_SECRET RS_KC_EVENT_READER_ADMIN_SECRET RS_KC_EVENT_READER_KORPORAT_SECRET RS_KC_ADMIN_MANAGER_SECRET RS_KC_IDP_WORKER_KORPORAT_SECRET RS_KC_IDP_WORKER_PASIEN_SECRET RS_KC_IDP_WORKER_ADMIN_SECRET \
RS_KC_EVENT_READER_NAKES_SECRET RS_KC_IDP_WORKER_NAKES_SECRET"

# ---------------------------------------------------------------- PKI uji (relay email dan tiruan SES)
(
  cd "$KERJA/pki"
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ca.key -out ca.pem -days 1 \
    -subj /CN=rs-e2e-ca -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign
  for nama in relay:DNS:email-relay otprelay:DNS:otp-relay ses:IP:127.0.0.1; do
    berkas="${nama%%:*}"
    printf 'subjectAltName=%s\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n' \
      "${nama#*:}" >"$berkas.ext"
    openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$berkas.key" -out "$berkas.csr" -subj "/CN=$berkas-e2e"
    openssl x509 -req -in "$berkas.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -out "$berkas.pem" -days 1 -extfile "$berkas.ext"
  done
  openssl pkcs12 -export -in ses.pem -inkey ses.key -out ses.p12 -passout env:SES_P12_PASSWORD
  rm -f ca.key ./*.csr
  chmod 644 ./*
) >"$KERJA/log/pki.log" 2>&1 || gagal "CA uji (lihat log pki)"

# ---------------------------------------------------------------- namespace jaringan + infrastruktur
UID_GID="$(id -u):$(id -g)"
echo "==> namespace jaringan: PostgreSQL Keycloak, port Keycloak/OpenBao/Valkey/S3 di 127.0.0.1"
NS="rs-e2e-ns-$$-$RANDOM"
POSTGRES_PASSWORD="$KC_DB_PASSWORD" docker run -d --name "$NS" \
  -p 127.0.0.1::8080 -p 127.0.0.1::8200 -p 127.0.0.1::6379 -p 127.0.0.1::8333 \
  --add-host email-relay:127.0.0.1 --add-host otp-relay:127.0.0.1 -e POSTGRES_PASSWORD -e POSTGRES_USER=keycloak -e POSTGRES_DB=keycloak \
  "$IMG_PG" -c listen_addresses=127.0.0.1 >/dev/null
port_ns() { docker port "$NS" "$1/tcp" | sed -n 's/^127\.0\.0\.1:\([0-9]*\)$/\1/p' | sed -n '1p'; }
KC_PORT="$(port_ns 8080)"
BAO_PORT="$(port_ns 8200)"
VALKEY_PORT="$(port_ns 6379)"
S3_PORT="$(port_ns 8333)"
KC_URL="http://127.0.0.1:$KC_PORT"
BAO_ADDR="http://127.0.0.1:$BAO_PORT"
S3_URL="http://127.0.0.1:$S3_PORT"
for _ in $(seq 1 60); do
  docker exec "$NS" pg_isready -h 127.0.0.1 -U keycloak -d keycloak >/dev/null 2>&1 && break
  sleep 1
done

echo "==> OpenBao dev, Valkey, SeaweedFS"
# Layanan yang dipublikasikan mendengar di 0.0.0.0 di dalam namespace: penerusan port Docker masuk lewat IP kontainer,
# bukan loopback. Server volume SeaweedFS dipindah dari 8080 (dipakai Keycloak di namespace yang sama). Port host tetap hanya di 127.0.0.1 (-p 127.0.0.1::PORT); PostgreSQL Keycloak tidak dipublikasikan.
BAO="rs-e2e-bao-$$-$RANDOM"
BAO_DEV_ROOT_TOKEN_ID="$BAO_TOKEN" docker run -d --name "$BAO" --network "container:$NS" --cap-add IPC_LOCK \
  -e BAO_DEV_ROOT_TOKEN_ID -e BAO_DEV_LISTEN_ADDRESS=0.0.0.0:8200 "$IMG_BAO" server -dev >/dev/null
VK="rs-e2e-valkey-$$-$RANDOM"
docker run -d --name "$VK" --network "container:$NS" -e VALKEY_PASSWORD "$IMG_VALKEY" \
  sh -c 'umask 077 && printf "bind 0.0.0.0\nport 6379\nrequirepass %s\n" "$VALKEY_PASSWORD" >/tmp/valkey.conf &&
    exec valkey-server /tmp/valkey.conf' >/dev/null
S3C="rs-e2e-s3-$$-$RANDOM"
docker run -d --name "$S3C" --network "container:$NS" -e S3_ACCESS_KEY -e S3_SECRET_KEY --entrypoint sh "$IMG_S3" -c \
  'printf "{\"identities\":[{\"name\":\"dev\",\"credentials\":[{\"accessKey\":\"%s\",\"secretKey\":\"%s\"}],\"actions\":[\"Admin\",\"Read\",\"Write\",\"List\",\"Tagging\"]}]}" "$S3_ACCESS_KEY" "$S3_SECRET_KEY" >/tmp/s3.json && exec weed server -dir=/data -ip.bind=0.0.0.0 -s3 -s3.port=8333 -s3.config=/tmp/s3.json -master.volumeSizeLimitMB=64 -volume.max=100 -volume.port=18080' >/dev/null

siap=""
for _ in $(seq 1 60); do
  if docker exec -e BAO_ADDR=http://127.0.0.1:8200 "$BAO" bao status >/dev/null 2>&1; then siap=1; break; fi
  sleep 1
done
[ -n "$siap" ] || gagal "OpenBao dev tidak siap"
# Kunci sintetis sekali pakai: Transit DEK, blind index NIK, rahasia BFF, rahasia klien worker IdP, kunci SES relay
# (contoh fiktif dokumentasi AWS, tidak pernah dikirim ke AWS).
export SES_TIRUAN_KEY_ID="AKIAIOSFODNN7EXAMPLE" SES_TIRUAN_SECRET="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
BIDX="$(head -c 32 /dev/urandom | base64 | tr -d '\n')" SK_KORPORAT="$(acak_b64url32)" SK_BACKOFFICE="$(acak_b64url32)" \
  docker exec -i -e BAO_ADDR=http://127.0.0.1:8200 -e BAO_TOKEN -e BIDX -e SK_KORPORAT -e SK_BACKOFFICE \
  -e RS_KC_KORPORAT_BFF_SECRET -e RS_KC_BACKOFFICE_BFF_SECRET -e RS_KC_IDP_WORKER_KORPORAT_SECRET -e VALKEY_PASSWORD \
  -e RS_KC_IDP_WORKER_PASIEN_SECRET -e RS_KC_IDP_WORKER_ADMIN_SECRET -e SES_TIRUAN_KEY_ID -e SES_TIRUAN_SECRET \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY \
  "$BAO" sh -euc '
    # Nilai rahasia hanya lewat variabel lingkungan (-e NAMA) dan berkas sementara di kontainer (`kunci=@berkas`),
    # tidak pernah di argumen proses docker atau bao (review F1-T110 L3/F-1, KEPUTUSAN-976).
    d=$(mktemp -d)
    for v in BIDX SK_KORPORAT SK_BACKOFFICE RS_KC_KORPORAT_BFF_SECRET RS_KC_BACKOFFICE_BFF_SECRET \
      RS_KC_IDP_WORKER_KORPORAT_SECRET RS_KC_IDP_WORKER_PASIEN_SECRET RS_KC_IDP_WORKER_ADMIN_SECRET VALKEY_PASSWORD SES_TIRUAN_KEY_ID SES_TIRUAN_SECRET \
      KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY; do
      eval "printf %s \"\$$v\"" >"$d/$v"
    done
    bao secrets enable transit >/dev/null
    bao write -f transit/keys/rs-dek-kek type=aes256-gcm96 >/dev/null
    # CR-048 B48-T5 (KEPUTUSAN-1351): kunci turunan penyangga nomor WhatsApp pendaftaran pasien.
    bao write -f transit/keys/idp-phone type=aes256-gcm96 derived=true >/dev/null
    bao kv put secret/ruang-sehat/blind-index/nik 1=@"$d/BIDX" >/dev/null
    bao kv put secret/rs/bff/korporat oidc_client_secret=@"$d/RS_KC_KORPORAT_BFF_SECRET" \
      valkey_password=@"$d/VALKEY_PASSWORD" session_key=@"$d/SK_KORPORAT" session_key_id=e2e-1 >/dev/null
    bao kv put secret/rs/bff/backoffice oidc_client_secret=@"$d/RS_KC_BACKOFFICE_BFF_SECRET" \
      valkey_password=@"$d/VALKEY_PASSWORD" session_key=@"$d/SK_BACKOFFICE" session_key_id=e2e-1 >/dev/null
    bao kv put secret/ruang-sehat/idp-worker/korporat client_secret=@"$d/RS_KC_IDP_WORKER_KORPORAT_SECRET" >/dev/null
    bao kv put secret/ruang-sehat/idp-worker/pasien client_secret=@"$d/RS_KC_IDP_WORKER_PASIEN_SECRET" >/dev/null
    bao kv put secret/ruang-sehat/idp-worker/admin client_secret=@"$d/RS_KC_IDP_WORKER_ADMIN_SECRET" >/dev/null
    bao kv put secret/ruang-sehat/ses/email-relay access_key_id=@"$d/SES_TIRUAN_KEY_ID" \
      secret_access_key=@"$d/SES_TIRUAN_SECRET" >/dev/null
    bao kv put secret/ruang-sehat/otp-relay bearer=@"$d/KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN" \
      mac_key=@"$d/KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY" mac_key_id=e2e-1 >/dev/null
    rm -rf "$d"
  ' || gagal "kunci sintetis OpenBao tidak tertulis"

siap=""
for _ in $(seq 1 60); do
  if curl -s -o /dev/null "$S3_URL/"; then siap=1; break; fi
  sleep 1
done
[ -n "$siap" ] || gagal "SeaweedFS tidak siap"
BUCKET_PREFIX="rs-e2e-"
for b in identity-document clinical claim-evidence license-document export public-content public-catalog; do
  for _ in $(seq 1 30); do
    if echo "s3.bucket.create -name $BUCKET_PREFIX$b" | docker exec -i "$S3C" weed shell -master=127.0.0.1:9333 >/dev/null 2>&1; then break; fi
    sleep 1
  done
done

echo "==> tiruan SES HTTPS dan relay email (ADR-026)"
SES="rs-e2e-ses-$$-$RANDOM"
SES_TIRUAN_P12_PASSWORD="$SES_P12_PASSWORD" docker run -d --name "$SES" --network "container:$NS" --user "$UID_GID" \
  -e SES_TIRUAN_P12_PASSWORD -e SES_TIRUAN_KEY_ID -e SES_TIRUAN_SECRET \
  -v "$ROOT/infra/keycloak/test/SesTiruan.java:/t/SesTiruan.java:ro" -v "$KERJA/pki:/pki:ro" \
  -v "$KERJA/mail:/mail" -v "$KERJA/ses-json:/ses-json" \
  --entrypoint java "$IMG_KC_DASAR" /t/SesTiruan.java 18443 /pki/ses.p12 /mail /ses-json >/dev/null
tunggu_log() { # tunggu_log <kontainer> <teks> <detik>
  local i
  for i in $(seq 1 "$3"); do
    if docker logs "$1" 2>&1 | grep -q "$2"; then return 0; fi
    sleep 1
  done
  return 1
}
tunggu_log "$SES" "ses-tiruan siap" 90 || { docker logs --tail 20 "$SES" >&2; gagal "tiruan SES tidak siap"; }
RELAY="rs-e2e-relay-$$-$RANDOM"
OPENBAO_TOKEN="$BAO_TOKEN" docker run -d --name "$RELAY" --network "container:$NS" --user "$UID_GID" \
  -v "$BIN:/relay/rs-backend:ro" -v "$KERJA/pki:/pki:ro" \
  -e LOG_LEVEL=info -e DEPLOY_ENV=local -e EMAIL_RELAY_BIND="127.0.0.1:2525" \
  -e EMAIL_RELAY_TLS_CERT_FILE=/pki/relay.pem -e EMAIL_RELAY_TLS_KEY_FILE=/pki/relay.key \
  -e EMAIL_RELAY_ALLOWED_FROM="$RS_KC_SMTP_FROM" -e SES_CONFIGURATION_SET=rs-keycloak-e2e \
  -e EMAIL_RELAY_PER_RECIPIENT_PER_HOUR=1000 -e SES_LOCAL_ENDPOINT="https://127.0.0.1:18443" -e SES_CA_FILE=/pki/ca.pem \
  -e OPENBAO_ADDR=http://127.0.0.1:8200 -e OPENBAO_TOKEN -e SES_CREDENTIALS_KV_PATH=ruang-sehat/ses/email-relay \
  --entrypoint /relay/rs-backend "$IMG_PG" email-relay >/dev/null
tunggu_log "$RELAY" "relay_listening" 60 || { docker logs --tail 20 "$RELAY" >&2; gagal "relay email tidak siap"; }
echo "==> otp-relay pengirim static (rs-backend otp-relay, otp-relay:$OTP_RELAY_PORT, kode tetap acak per run)"
OTP_RELAY="rs-e2e-otp-relay-$$-$RANDOM"
OPENBAO_TOKEN="$BAO_TOKEN" docker run -d --name "$OTP_RELAY" --network "container:$NS" --user "$UID_GID" \
  -v "$BIN:/relay/rs-backend:ro" -v "$KERJA/pki:/pki:ro" \
  -e LOG_LEVEL=info -e DEPLOY_ENV=local -e OTP_SENDER=static -e OTP_STATIC_CODE -e OTP_INBOUND=simulator \
  -e OTP_RELAY_BIND="127.0.0.1:$OTP_RELAY_PORT" -e OTP_RELAY_GLOBAL_PER_MINUTE=1000 \
  -e OTP_RELAY_TLS_CERT_FILE=/pki/otprelay.pem -e OTP_RELAY_TLS_KEY_FILE=/pki/otprelay.key \
  -e OPENBAO_ADDR=http://127.0.0.1:8200 -e OPENBAO_TOKEN -e OTP_RELAY_KV_PATH=ruang-sehat/otp-relay \
  --entrypoint /relay/rs-backend "$IMG_PG" otp-relay >/dev/null
tunggu_log "$OTP_RELAY" "mfa_relay_started" 60 || { docker logs --tail 20 "$OTP_RELAY" >&2; gagal "otp-relay tidak siap"; }

echo "==> Keycloak kustom (infra/keycloak/Dockerfile) dan realm sebagai kode"
docker build --iidfile "$KERJA/kc-image.id" -f infra/keycloak/Dockerfile infra/keycloak >"$KERJA/log/kc-build.log" 2>&1 ||
  { tail -n 30 "$KERJA/log/kc-build.log" >&2; gagal "build image Keycloak"; }
KC="rs-e2e-kc-$$-$RANDOM"
KC_BOOTSTRAP_ADMIN_USERNAME="$KC_ADMIN_USER" KC_BOOTSTRAP_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD" \
  docker run -d --name "$KC" --network "container:$NS" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME -e KC_BOOTSTRAP_ADMIN_PASSWORD \
  -e KC_DB_URL=jdbc:postgresql://127.0.0.1:5432/keycloak -e KC_DB_USERNAME=keycloak -e KC_DB_PASSWORD \
  -e KC_TRUSTSTORE_PATHS=/opt/keycloak/conf/truststores \
  -e RS_KC_KORPORAT_DAFTAR_URL="$KORPORAT_ORIGIN/daftar" \
  -e RS_KC_KORPORAT_BANTUAN_AKSES_URL="$KORPORAT_ORIGIN/bantuan-akses" \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__DEPLOY_ENV=local \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_URL="https://otp-relay:$OTP_RELAY_PORT/otp/v1/challenges" \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_CA_FILE=/opt/keycloak/conf/truststores/rs-e2e-ca.pem \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY_ID=e2e-1 \
  -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__FACTOR_MODE="$E2E_WA_MODE" \
  -v "$KERJA/pki/ca.pem:/opt/keycloak/conf/truststores/rs-e2e-ca.pem:ro" \
  "$(cat "$KERJA/kc-image.id")" start --optimized --http-enabled=true --hostname-strict=false >/dev/null
python3 - "$KC_URL" <<'PY' || { docker logs --tail 30 "$KC" >&2; gagal "Keycloak tidak siap dalam 240 detik"; }
import sys, time, urllib.request
batas = time.time() + 240
while time.time() < batas:
    try:
        if urllib.request.urlopen(sys.argv[1] + "/realms/master", timeout=5).status == 200:
            sys.exit(0)
    except Exception:
        pass
    time.sleep(2)
sys.exit(1)
PY
# Realm sebagai kode lewat penjaga penerapan (TD-226, KEPUTUSAN-881-888; syarat C-1 di TD-189): pra-impor (factory
# terdaftar; realm korporat yang ada ditutup) -> keycloak-config-cli -> pasca-impor (alur terikat sama dengan berkas;
# hanya langkah ini yang membuka realm korporat, berkasnya "enabled": false). keycloak-config-cli yang gagal atau run
# yang terputus menjalankan `pasca-impor --impor-gagal` (memeriksa dan menutup, tidak pernah membuka). Kunci flock per
# Keycloak tujuan seperti keycloak-check.sh, walau Keycloak ini milik run ini saja (port dan admin acak).
echo "==> test unit penjaga penerapan realm (tanpa Docker)"
python3 -I -B infra/keycloak/test/test_keycloak_deploy_guard.py >"$KERJA/log/penjaga-unit.log" 2>&1 ||
  { tail -n 30 "$KERJA/log/penjaga-unit.log" >&2; gagal "test unit penjaga penerapan realm"; }
exec 9>"${TMPDIR:-/tmp}/rs-keycloak-realm-$(printf '%s' "$KC_URL" | tr -c 'A-Za-z0-9' '_').lock"
flock -x -w 900 9 || gagal "penerapan realm lain ke $KC_URL masih berjalan"
echo "==> pra-impor (keycloak_deploy_guard.py)"
penjaga_realm pra-impor >"$KERJA/log/penjaga-pra-impor.log" 2>&1 ||
  { tail -n 30 "$KERJA/log/penjaga-pra-impor.log" >&2; gagal "pra-impor (keycloak-config-cli tidak dijalankan)"; }
PASCA_PERLU=1
echo "==> keycloak-config-cli"
# shellcheck disable=SC2086 # daftar nama variabel sengaja dipecah menjadi beberapa -e
if ! KEYCLOAK_USER="$KC_ADMIN_USER" KEYCLOAK_PASSWORD="$KC_ADMIN_PASSWORD" docker run --rm --network "container:$NS" \
  -v "$ROOT/infra/keycloak/realms:/config:ro" \
  -e KEYCLOAK_URL=http://127.0.0.1:8080 -e KEYCLOAK_USER -e KEYCLOAK_PASSWORD \
  -e KEYCLOAK_AVAILABILITYCHECK_ENABLED=true -e KEYCLOAK_AVAILABILITYCHECK_TIMEOUT=120s \
  -e 'IMPORT_FILES_LOCATIONS=/config/*.json' -e IMPORT_VARSUBSTITUTION_ENABLED=true -e IMPORT_CACHE_ENABLED=false \
  $(for v in $VAR_REALM; do printf -- '-e %s ' "$v"; done) \
  "$IMG_CLI" >"$KERJA/log/config-cli.log" 2>&1; then
  tail -n 30 "$KERJA/log/config-cli.log" >&2
  penjaga_realm pasca-impor --impor-gagal >"$KERJA/log/penjaga-pasca-impor.log" 2>&1 || true
  PASCA_PERLU=""
  gagal "keycloak-config-cli"
fi
echo "==> pasca-impor (realm korporat dibuka hanya bila lulus)"
hasil_pasca=0
penjaga_realm pasca-impor >"$KERJA/log/penjaga-pasca-impor.log" 2>&1 || hasil_pasca=$?
PASCA_PERLU=""
flock -u 9
exec 9>&-
[ "$hasil_pasca" -eq 0 ] || { tail -n 30 "$KERJA/log/penjaga-pasca-impor.log" >&2; gagal "pasca-impor (realm yang berbeda ditutup)"; }
tail -n 1 "$KERJA/log/penjaga-pasca-impor.log"

# ---------------------------------------------------------------- database: role worker dan pemilik skema
# Superuser kontainer db-ephemeral (URL audit tamper dengan database aplikasi): hanya untuk penyiapan uji
# (password login rs_worker, fixture admin), tidak pernah dipakai proses aplikasi.
SU_APP_URL="${RS_TEST_DB_AUDIT_TAMPER_URL/\/ruang_sehat_audit\?/\/ruang_sehat?}"
WORKER_PW="$(acak | tr -dc 'a-zA-Z0-9')"
# psql_url <NAMA_VARIABEL_URL> [argumen psql...]: URL berpassword tidak pernah menjadi argumen proses (review F1-T110
# L3/F-1, KEPUTUSAN-976). URL dibaca Python lewat variabel lingkungan dan diteruskan ke psql sebagai PG*.
psql_url() {
  local nama="$1" host port user pass db
  shift
  {
    read -r host
    read -r port
    read -r user
    read -r pass
    read -r db
  } < <(URL_PG="${!nama}" python3 -I -c 'import os, urllib.parse as u
p = u.urlsplit(os.environ["URL_PG"])
print(p.hostname); print(p.port); print(u.unquote(p.username or "")); print(u.unquote(p.password or "")); print(p.path.lstrip("/"))')
  PGHOST="$host" PGPORT="$port" PGUSER="$user" PGPASSWORD="$pass" PGDATABASE="$db" PGSSLMODE=disable psql -X "$@"
}
printf "ALTER ROLE rs_worker PASSWORD '%s';\n" "$WORKER_PW" | psql_url SU_APP_URL -q -v ON_ERROR_STOP=1 >/dev/null ||
  gagal "password rs_worker"
WORKER_DB_URL="$(URL_PG="$RS_TEST_DB_APP_URL" PW_PG="$WORKER_PW" python3 -I -c 'import os, urllib.parse as u
p = u.urlsplit(os.environ["URL_PG"])
print(p._replace(netloc="rs_worker:" + os.environ["PW_PG"] + "@" + str(p.hostname) + ":" + str(p.port)).geturl())')"

# ---------------------------------------------------------------- rs-backend api, worker, audit-relay
VALKEY_URL="redis://:$VALKEY_PASSWORD@127.0.0.1:$VALKEY_PORT"
export LOG_LEVEL=info DEPLOY_ENV=local OPENBAO_ADDR="$BAO_ADDR" OPENBAO_TOKEN="$BAO_TOKEN"
mulai() { # mulai <nama log> <fungsi>: proses latar (subshell), PID dicatat untuk dibersihkan
  local nama="$1"
  shift
  "$@" >"$KERJA/log/$nama.log" 2>&1 &
  PIDS="$PIDS $!"
}
# Konfigurasi proses lewat `export` di subshell latar, bukan `env VAR=nilai`: URL database, URL Valkey, dan rahasia
# klien tidak pernah menjadi argumen proses (review F1-T110 L3/F-1).
proses_api() {
  export HTTP_BIND="127.0.0.1:$API_PORT" API_DATABASE_URL="$RS_TEST_DB_APP_URL" API_VALKEY_URL="$VALKEY_URL" \
    API_AUDIT_READER_DATABASE_URL="$RS_TEST_DB_AUDIT_READER_URL" \
    AUTH_ADMIN_ISSUER="$KC_URL/realms/admin" AUTH_ADMIN_JWKS_URL="$KC_URL/realms/admin/protocol/openid-connect/certs" \
    AUTH_ADMIN_AUDIENCE=rs-backoffice-api \
    AUTH_PATIENT_ISSUER="$KC_URL/realms/pasien" AUTH_PATIENT_JWKS_URL="$KC_URL/realms/pasien/protocol/openid-connect/certs" \
    AUTH_PATIENT_AUDIENCE=rs-patient-api \
    AUTH_CORPORATE_ISSUER="$KC_URL/realms/korporat" \
    AUTH_CORPORATE_JWKS_URL="$KC_URL/realms/korporat/protocol/openid-connect/certs" \
    AUTH_CORPORATE_AUDIENCE=rs-corporate-api \
    AUTH_HEALTH_WORKER_ISSUER="$KC_URL/realms/nakes" \
    AUTH_HEALTH_WORKER_JWKS_URL="$KC_URL/realms/nakes/protocol/openid-connect/certs" \
    AUTH_HEALTH_WORKER_AUDIENCE=rs-health-worker-api \
    NIK_BLIND_INDEX_KV_PATH=ruang-sehat/blind-index/nik API_DEK_CACHE_TTL_SECONDS=300 API_DEK_CACHE_CAPACITY=1024 \
    OBJECT_STORAGE_ENDPOINT="$S3_URL" OBJECT_STORAGE_REGION=us-east-1 OBJECT_STORAGE_ADDRESSING=path \
    OBJECT_STORAGE_ACCESS_KEY_ID="$S3_ACCESS_KEY" OBJECT_STORAGE_SECRET_ACCESS_KEY="$S3_SECRET_KEY" \
    OBJECT_STORAGE_BUCKET_PREFIX="$BUCKET_PREFIX"
  # Pemulihan akses HR (A32-T15 P10, KEPUTUSAN-1260): pengajuan publik dan alur petugas hidup hanya di proses ini.
  # Bukan production (DEPLOY_ENV=local; config menolak flag ini di production, TD-242). Worker tidak diberi flag.
  export CORPORATE_RECOVERY_ENABLED=true
  # Rekening penagihan DUMMY (CR-047 Paket 5a, KEPUTUSAN-1321, E2E pesan KEPUTUSAN-1360): nomor semua nol dibolehkan di
  # luar production dan bukan rekening sungguhan. Sejak CR-057 Paket 4A (US-1909 AC7) rekening ini tidak lagi masuk
  # invoice korporat; tetap diisi untuk pencatatan mutasi bank (US-1910, backoffice-mutasi) dan supaya korporat-tagihan
  # membuktikan rekening konfigurasi tidak pernah tampil. Jangka jatuh tempo bawaan 14 hari kalender (KEPUTUSAN-1322).
  export CORPORATE_BILLING_BANK_NAME="Bank Uji Sintetis" CORPORATE_BILLING_ACCOUNT_HOLDER="PT Uji Sintetis Ruang Sehat" \
    CORPORATE_BILLING_ACCOUNT_NUMBER="0000000000"
  # Undangan peserta (US-1908, korporat-pesan PS-8): nilai UJI, bukan keputusan bisnis (PT-63, PB-24, batas kirim ulang
  # belum dijawab pemilik). Hanya proses `api` (kirim ulang HR); `worker` tidak diberi pengaturan undangan, jadi tidak
  # ada email undangan dan status undangan di E2E deterministik.
  export CORPORATE_INVITATION_SEND_AFTER=paid CORPORATE_INVITATION_VALIDITY_HOURS=72 \
    CORPORATE_INVITATION_RESEND_PER_PARTICIPANT_PER_DAY=3 CORPORATE_INVITATION_RESEND_PER_COMPANY_PER_DAY=50
  # Pembayaran invoice korporat dengan DOKU SIMULASI (KEPUTUSAN-1773, US-1921/US-1922, korporat-bayar.spec.ts): halaman
  # bayar tiruan di web korporat, tanpa panggilan ke DOKU. Config menolak mode ini di production. Hanya proses `api`
  # (pelunasan simulasi diproses langsung di permintaan); `worker` tanpa pembayaran korporat, jadi job notifikasi yang
  # tetap antre dan rekonsiliasi terjadwal tidak berjalan. Invoice klinik tanpa rekening settlement Aktif tetap tanpa
  # metode (US-1921 AC8), sehingga spec lain yang tidak menyiapkan rekening tidak berubah perilakunya.
  export CORPORATE_PAYMENT_GATEWAY=simulation DOKU_SIMULATION_PAGE_URL="$KORPORAT_ORIGIN/tagihan/simulasi-pembayaran"
  exec "$BIN" api
}
proses_worker() {
  # KEYCLOAK_EVENT_POLL_SECS=2 mempercepat pengambil event dibanding bawaan; latensi aktivasi production tidak diuji
  # (TD-191).
  export WORKER_DATABASE_URL="$WORKER_DB_URL" WORKER_VALKEY_URL="$VALKEY_URL" \
    KEYCLOAK_ADMIN_URL="$KC_URL" KEYCLOAK_EVENT_POLL_SECS=2 KEYCLOAK_EVENT_RETRY_SECS=2 \
    KEYCLOAK_EVENT_SECRET_PASIEN="$RS_KC_EVENT_READER_PASIEN_SECRET" \
    KEYCLOAK_EVENT_SECRET_ADMIN="$RS_KC_EVENT_READER_ADMIN_SECRET" \
    KEYCLOAK_EVENT_SECRET_KORPORAT="$RS_KC_EVENT_READER_KORPORAT_SECRET" \
    IDP_WORKER_REALMS=korporat,pasien,admin IDP_WORKER_KV_PATH_KORPORAT=ruang-sehat/idp-worker/korporat \
    IDP_WORKER_KV_PATH_PASIEN=ruang-sehat/idp-worker/pasien IDP_WORKER_KV_PATH_ADMIN=ruang-sehat/idp-worker/admin \
    IDP_WORKER_POLL_MS=500
  exec "$BIN" worker
}
proses_audit_relay() {
  export AUDIT_RELAY_DATABASE_URL="$RS_TEST_DB_RELAY_URL" AUDIT_WRITER_DATABASE_URL="$RS_TEST_DB_AUDIT_WRITER_URL" \
    AUDIT_ANCHOR_DIR="$KERJA/anchor" AUDIT_RELAY_POLL_MS=200
  exec "$BIN" audit-relay
}
echo "==> rs-backend api (127.0.0.1:$API_PORT), worker, audit-relay"
mulai api proses_api
mulai worker proses_worker
mulai audit-relay proses_audit_relay

siap=""
for _ in $(seq 1 120); do
  if curl -fs -o /dev/null "$API_ORIGIN/health/ready"; then siap=1; break; fi
  sleep 1
done
[ -n "$siap" ] || { tail -n 30 "$KERJA/log/api.log" >&2; gagal "rs-backend api tidak siap"; }

# ---------------------------------------------------------------- Next.js standalone
echo "==> web/korporat ($KORPORAT_ORIGIN), web/backoffice ($BACKOFFICE_ORIGIN), web/situs ($SITUS_ORIGIN)"
bff_env() { # bff_env <app> <origin> <realm> <client>
  printf '%s\n' "BFF_APP_NAME=$1" "BFF_APP_ORIGIN=$2" "BFF_OIDC_ISSUER=$KC_URL/realms/$3" "BFF_OIDC_CLIENT_ID=$4" \
    "BFF_OIDC_REDIRECT_URI=$2/auth/callback" "BFF_API_BASE_URL=$API_ORIGIN" \
    "BFF_VALKEY_URL=redis://127.0.0.1:$VALKEY_PORT/0" "BFF_OPENBAO_KV_MOUNT=secret" "BFF_OPENBAO_KV_PATH=rs/bff/$1"
}
mulai_next() { # mulai_next <app> <port> [VAR=nilai...]
  local app="$1" port="$2"
  shift 2
  (cd "web/$app/.next/standalone/$app" && exec env PORT="$port" HOSTNAME=127.0.0.1 NODE_ENV=production "$@" node server.js) \
    >"$KERJA/log/$app.log" 2>&1 &
  PIDS="$PIDS $!"
}
# shellcheck disable=SC2046 # satu VAR=nilai per baris, tanpa spasi
mulai_next korporat "$KORPORAT_NEXT_PORT" $(bff_env korporat "$KORPORAT_ORIGIN" korporat rs-korporat-bff) \
  KORPORAT_UPLOAD_ORIGIN="$S3_URL"
# shellcheck disable=SC2046
mulai_next backoffice "$BACKOFFICE_PORT" $(bff_env backoffice "$BACKOFFICE_ORIGIN" admin rs-backoffice-bff) \
  BACKOFFICE_UPLOAD_ORIGIN="$S3_URL" BACKOFFICE_DOCUMENT_ORIGIN="$S3_URL"
# Situs produksi hanya merender tautan member area berskema https (tautan-korporat.ts, fail-closed); alamat https
# sintetis ini hanya diperiksa bentuk tautannya, formulir korporat dibuka langsung di origin uji.
mulai_next situs "$SITUS_PORT" SITUS_API_BASE_URL="$API_ORIGIN" SITUS_KORPORAT_URL="https://korporat.uji.invalid"
# Host korporat lewat Caddy: rute pendaftaran publik dan dua rute POST pemulihan akses publik ke API, selebihnya ke
# Next.js (sama dengan production; pola impor di komentar infra/caddy/snippets/korporat-pemulihan-publik.caddy).
cat >"$KERJA/Caddyfile" <<CADDY
{
	admin off
	auto_https off
	persist_config off
}
import /etc/caddy/snippets/korporat-pendaftaran-publik.caddy
import /etc/caddy/snippets/korporat-pemulihan-publik.caddy
http://127.0.0.1:$KORPORAT_PORT {
	bind 127.0.0.1
	import korporat_pendaftaran_publik 127.0.0.1:$API_PORT
	import korporat_pemulihan_publik 127.0.0.1:$API_PORT
	handle {
		reverse_proxy 127.0.0.1:$KORPORAT_NEXT_PORT
	}
}
CADDY
CADDY="rs-e2e-caddy-$$-$RANDOM"
docker run -d --name "$CADDY" --network host --user "$UID_GID" -e XDG_DATA_HOME=/tmp -e XDG_CONFIG_HOME=/tmp \
  -v "$KERJA/Caddyfile:/etc/caddy/Caddyfile:ro" -v "$ROOT/infra/caddy/snippets:/etc/caddy/snippets:ro" \
  "$IMG_CADDY" caddy run --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null
for asal in "$KORPORAT_ORIGIN" "$BACKOFFICE_ORIGIN" "$SITUS_ORIGIN"; do
  siap=""
  for _ in $(seq 1 60); do
    if curl -s -o /dev/null "$asal/"; then siap=1; break; fi
    sleep 1
  done
  [ -n "$siap" ] || gagal "server Next.js $asal tidak siap"
done

# ---------------------------------------------------------------- peramban (image resmi Playwright)
echo "==> peramban Chromium (Playwright run-server, $IMG_PW)"
PW="rs-e2e-pw-$$-$RANDOM"
docker run -d --name "$PW" --network host --init --user "$UID_GID" -e HOME=/tmp \
  -v "$ROOT/web/node_modules/.pnpm/playwright-core@$PW_VERSI/node_modules/playwright-core:/pw:ro" \
  "$IMG_PW" node /pw/cli.js run-server --port "$PW_PORT" --host 127.0.0.1 >/dev/null
tunggu_log "$PW" "Listening" 60 || { docker logs --tail 20 "$PW" >&2; gagal "Playwright run-server tidak siap"; }

# ---------------------------------------------------------------- Playwright
echo "==> Playwright (web/e2e)"
E2E_STATUS=0
(
  cd web
  export E2E_PW_WS="ws://127.0.0.1:$PW_PORT/" E2E_KORPORAT="$KORPORAT_ORIGIN" E2E_BACKOFFICE="$BACKOFFICE_ORIGIN" \
    E2E_SITUS="$SITUS_ORIGIN" E2E_API="$API_ORIGIN" E2E_KEYCLOAK="$KC_URL" E2E_PASIEN_REDIRECT="$RS_KC_PASIEN_MOBILE_REDIRECT_URI" E2E_MAIL_DIR="$KERJA/mail" E2E_OTP_CODE="$OTP_STATIC_CODE" E2E_WA_MODE="$E2E_WA_MODE" \
    E2E_KERJA="$KERJA" E2E_SITUS_KORPORAT_URL="https://korporat.uji.invalid" E2E_KC_ADMIN_USER="$KC_ADMIN_USER" E2E_KC_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD" \
    E2E_DB_SU_URL="$SU_APP_URL" E2E_DB_RELAY_URL="$RS_TEST_DB_RELAY_URL" E2E_DB_AUDIT_URL="$RS_TEST_DB_AUDIT_VERIFIER_URL"
  exec node node_modules/@playwright/test/cli.js test -c e2e/playwright.config.ts "$@"
) || E2E_STATUS=$?

# ---------------------------------------------------------------- E2E-8: rantai audit
echo "==> rantai audit (rs-backend audit-verify, sekali jalan)"
AUDIT_STATUS=0
sisa=""
for _ in $(seq 1 120); do
  sisa="$(psql_url RS_TEST_DB_RELAY_URL -At -c 'SELECT count(*) FROM app.audit_outbox' 2>/dev/null || echo "?")"
  [ "$sisa" = "0" ] && break
  sleep 1
done
if [ "$sisa" != "0" ]; then
  echo "outbox audit tidak habis direlay (sisa: $sisa)" >&2
  AUDIT_STATUS=1
elif ! (
  export AUDIT_VERIFIER_DATABASE_URL="$RS_TEST_DB_AUDIT_VERIFIER_URL" AUDIT_ANCHOR_DIR="$KERJA/anchor" AUDIT_VERIFY_ONCE=true
  exec "$BIN" audit-verify
) >"$KERJA/log/audit-verify.log" 2>&1; then
  tail -n 20 "$KERJA/log/audit-verify.log" >&2
  AUDIT_STATUS=1
else
  echo "audit-verify: rantai utuh"
fi

if [ "$E2E_STATUS" -ne 0 ] || [ "$AUDIT_STATUS" -ne 0 ]; then
  echo "e2e-korporat GAGAL (playwright=$E2E_STATUS, audit=$AUDIT_STATUS); log: set E2E_SIMPAN_LOG=<direktori>" >&2
  exit 1
fi
echo "e2e-korporat LULUS"
