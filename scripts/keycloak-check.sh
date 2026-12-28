#!/usr/bin/env bash
# scripts/keycloak-check.sh: menerapkan realm Keycloak sebagai kode (infra/keycloak/realms/*.json) dengan
# keycloak-config-cli, lalu menjalankan test konfigurasi dan perilaku ke Keycloak sungguhan (F1-T31; klien
# layanan pengambil event berhak minimum: F1-T34).
#
# Modul kritis T1 (ADR-011, CLAUDE.md). Dasar: docs/05-stack.md §7, KEPUTUSAN-85, KEPUTUSAN-190,
# KEPUTUSAN-199, KEPUTUSAN-201, KEPUTUSAN-203, KEPUTUSAN-231, ADR-026.
#
# Pakai:
#   bash scripts/keycloak-check.sh compose [rinci]
#       Keycloak compose lokal yang sedang berjalan (infra/local/compose.yaml, layanan `keycloak`, sehat).
#       Konfigurasi diterapkan lewat layanan `keycloak-config` (profil `alat`) dengan nilai dari
#       infra/local/.env. GAGAL bila Keycloak tidak berjalan atau belum sehat. Ini juga cara menerapkan
#       realm di lingkungan lokal. Skenario kode WhatsApp realm korporat memakai otp-relay compose (profil `otp`,
#       TD-200) dengan OTP_STATIC_CODE dari infra/local/.env; GAGAL bila otp-relay tidak berjalan/sehat.
#   bash scripts/keycloak-check.sh ephemeral [rinci]
#       Kontainer Keycloak sekali pakai dari image kustom infra/keycloak/Dockerfile yang dibangun saat test (A32-T2,
#       KEPUTUSAN-791; image dan konfigurasi server sama dengan compose), dijalankan `start --optimized` dengan
#       PostgreSQL sekali pakai sebagai pemilik namespace jaringan (KEPUTUSAN-792),
#       port acak di 127.0.0.1, kredensial admin dan secret klien acak sekali pakai. Untuk CI/verify.
#       Email realm berjalan end-to-end lewat relay ADR-026 sungguhan (F1-T36): Keycloak → STARTTLS ke
#       `email-relay` (rs-backend email-relay, sertifikat dari CA uji yang dibangkitkan saat test, dipercaya
#       lewat conf/truststores Keycloak) → tiruan SES HTTPS yang memvalidasi SigV4 (SesTiruan.java). Kunci
#       akses SES (contoh fiktif AWS) dibaca relay dari OpenBao dev sekali pakai. Tidak ada panggilan ke AWS.
#       TD-1920: juga menjalankan test Rust job sesi IdP (identity_session_keycloak) terhadap Keycloak ini dengan
#       PostgreSQL sekali pakai (scripts/db-ephemeral.sh; butuh sqlx-cli 0.9.1 seperti verify).
#   "rinci" mencetak setiap baris LULUS; tanpa itu hanya galat dan ringkasan.
#   KC_CHECK_WA_MODE=reverse bash scripts/keycloak-check.sh ephemeral [rinci]
#       Verifikasi WhatsApp mode reverse (ADR-037, CR-062 R5, TD-772): Keycloak ephemeral dengan factor-mode=reverse dan
#       otp-relay bersumber pesan masuk simulator (OTP_INBOUND=simulator, DEPLOY_ENV=local). Hanya skenario reverse
#       realm korporat dan pasien yang dijalankan (login, pendaftaran nomor, pengirim salah, dipakai ulang, sesi lain,
#       jeda buat kode baru, brute force); skenario mode keluar tetap di run bawaan (outbound). Hanya mode ephemeral.
#
# Butuh: docker, python3 (pustaka standar saja), cargo dan openssl (mode ephemeral). Kontainer bantu (penangkap
# SMTP pada mode compose; relay, tiruan SES, dan OpenBao pada mode ephemeral) berada di namespace jaringan
# kontainer Keycloak (hanya 127.0.0.1) dan selalu dihapus saat keluar.
# Tidak ada rahasia di berkas ini; nilai rahasia tidak dicetak. Jangan dipakai ke staging/production.

set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  echo "pakai: bash scripts/keycloak-check.sh compose|ephemeral [rinci]" >&2
  exit 2
fi
MODE="$1"
RINCI="${2:-}"
case "$MODE" in compose | ephemeral) ;; *)
  echo "mode tidak dikenal: $MODE" >&2
  exit 2
  ;;
esac
if [ -n "$RINCI" ] && [ "$RINCI" != "rinci" ]; then
  echo "argumen kedua hanya boleh 'rinci'" >&2
  exit 2
fi
# Mode faktor WhatsApp (ADR-037, TD-772): bawaan outbound (kode dikirim, seluruh skenario); reverse hanya ephemeral.
KC_CHECK_WA_MODE="${KC_CHECK_WA_MODE:-outbound}"
case "$KC_CHECK_WA_MODE" in outbound | reverse) ;; *)
  echo "KC_CHECK_WA_MODE hanya outbound atau reverse" >&2
  exit 2
  ;;
esac
if [ "$KC_CHECK_WA_MODE" = "reverse" ] && [ "$MODE" != "ephemeral" ]; then
  echo "KC_CHECK_WA_MODE=reverse hanya untuk mode ephemeral (Keycloak compose memakai factor-mode dari infra/local)" >&2
  exit 2
fi
export KC_CHECK_WA_MODE
# Mode reverse: otp-relay menyalakan simulator pesan masuk (OTP_INBOUND tidak diset = rute reverse mati, mode keluar
# tidak berubah) dan Keycloak memakai factor-mode=reverse.
RELAY_EKSTRA=()
KC_EKSTRA=()
if [ "$KC_CHECK_WA_MODE" = "reverse" ]; then
  RELAY_EKSTRA=(-e OTP_INBOUND=simulator)
  KC_EKSTRA=(-e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__FACTOR_MODE=reverse)
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="infra/local/compose.yaml"
SINK_PORT=2526
SES_PORT=18443
# otp-relay uji (A32-T4): HTTPS di namespace jaringan Keycloak, nama otp-relay diarahkan ke 127.0.0.1.
OTP_RELAY_PORT=18444
SINK=""
RELAY=""
OTP_RELAY=""
BAO=""
KC_EPHEMERAL=""
PG_EPHEMERAL=""
KERJA="$(mktemp -d)"
# F-2 review keamanan TD-226: 1 sesudah pra-impor lulus, kosong lagi sesudah pasca-impor (biasa atau impor gagal) selesai.
PASCA_PERLU=""

bersihkan() {
  local c
  # Proses terputus di antara pra-impor dan pasca-impor (galat, Ctrl-C, TERM): periksa dan tutup tanpa pernah membuka,
  # SEBELUM kontainer dihapus (realm compose tetap ada sesudah run).
  if [ -n "$PASCA_PERLU" ]; then
    PASCA_PERLU=""
    echo "==> pasca-impor --impor-gagal (run terputus sebelum pasca-impor selesai)" >&2
    penjaga_realm pasca-impor --impor-gagal || true
  fi
  for c in "$RELAY" "$OTP_RELAY" "$SINK" "$BAO" "$KC_EPHEMERAL" "$PG_EPHEMERAL"; do
    if [ -n "$c" ]; then docker rm -f "$c" >/dev/null 2>&1 || true; fi
  done
  rm -rf "$KERJA"
}
trap bersihkan EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

for alat in docker python3 flock; do
  if ! command -v "$alat" >/dev/null 2>&1; then
    echo "$alat tidak ditemukan di PATH" >&2
    exit 1
  fi
done
for f in "$COMPOSE_FILE" infra/keycloak/keycloak.conf infra/keycloak/realms/pasien.json infra/keycloak/realms/admin.json infra/keycloak/realms/korporat.json infra/keycloak/realms/nakes.json \
  infra/keycloak/test/keycloak_check.py infra/keycloak/test/kc_http.py infra/keycloak/test/keycloak_deploy_guard.py \
  infra/keycloak/test/test_keycloak_deploy_guard.py infra/keycloak/test/SmtpSink.java \
  infra/keycloak/test/SesTiruan.java \
  infra/keycloak/themes/ruang-sehat/login/theme.properties infra/keycloak/themes/ruang-sehat/login/login.ftl \
  infra/keycloak/themes/ruang-sehat-korporat/login/theme.properties infra/keycloak/themes/ruang-sehat-korporat/login/login.ftl \
  infra/keycloak/themes/ruang-sehat-korporat/login/template.ftl infra/keycloak/themes/ruang-sehat-korporat/login/login-rs-wa-otp.ftl \
  infra/keycloak/themes/ruang-sehat-korporat/login/login-rs-wa-enroll.ftl \
  infra/keycloak/themes/ruang-sehat-korporat/email/html/rs-wa-nomor-terdaftar.ftl \
  infra/keycloak/themes/ruang-sehat-korporat/email/text/rs-wa-nomor-terdaftar.ftl \
  infra/keycloak/themes/ruang-sehat-pasien/login/theme.properties infra/keycloak/themes/ruang-sehat-pasien/login/login-rs-wa-otp.ftl \
  infra/keycloak/themes/ruang-sehat-pasien/login/login-rs-wa-enroll.ftl \
  infra/keycloak/themes/ruang-sehat-pasien/email/html/rs-wa-nomor-terdaftar.ftl \
  infra/keycloak/themes/ruang-sehat-pasien/email/text/rs-wa-nomor-terdaftar.ftl \
  infra/keycloak/themes/ruang-sehat-admin/login/theme.properties infra/keycloak/themes/ruang-sehat-admin/login/template.ftl \
  infra/keycloak/themes/ruang-sehat-admin/login/login.ftl infra/keycloak/themes/ruang-sehat-admin/login/login-otp.ftl; do
  if [ ! -f "$f" ]; then
    echo "berkas tidak ada: $f" >&2
    exit 1
  fi
done

# S-1 review kode TD-204 (KEPUTUSAN-884): test unit penjaga penerapan realm (Admin REST tiruan) sebelum Docker apa pun.
echo "==> test unit penjaga penerapan realm (tanpa Docker)"
if ! python3 -I -B infra/keycloak/test/test_keycloak_deploy_guard.py >"$KERJA/penjaga-unit.log" 2>&1; then
  echo "GAGAL: test unit penjaga penerapan realm:" >&2
  cat "$KERJA/penjaga-unit.log" >&2
  exit 1
fi
tail -n 1 "$KERJA/penjaga-unit.log"

# Image dipin satu kali di compose.yaml (tag@digest), dipakai juga mode ephemeral.
baca_image() { # baca_image <awalan repo>
  sed -n "s|^[[:space:]]*image:[[:space:]]*\($1:[^[:space:]]*@sha256:[0-9a-f]*\)[[:space:]]*$|\1|p" "$COMPOSE_FILE" | sed -n '1p'
}
# Image Keycloak (A32-T2, KEPUTUSAN-791): image kustom dibangun dari infra/keycloak/Dockerfile di mode ephemeral
# (di bawah); kontainer bantu Java (penangkap SMTP, tiruan SES) memakai image dasar, yaitu baris FROM terakhir
# Dockerfile (tag@digest, satu-satunya pin Keycloak di repo).
DOCKERFILE_KC="$ROOT/infra/keycloak/Dockerfile"
IMG_KC_DASAR="$(sed -n 's|^FROM[[:space:]]\{1,\}\(quay\.io/keycloak/keycloak:[^[:space:]@]*@sha256:[0-9a-f]\{64\}\)[[:space:]]*$|\1|p' "$DOCKERFILE_KC" | sed -n '$p')"
IMG_CLI="$(baca_image adorsys/keycloak-config-cli)"
# Mode ephemeral: OpenBao dev untuk kunci SES relay; image postgres (Debian, glibc >= 2.38) hanya sebagai
# lingkungan jalan biner relay hasil `cargo build` (biner butuh glibc 2.38; image Keycloak memuat 2.34).
IMG_BAO="$(baca_image openbao/openbao)"
IMG_PG="$(sed -n 's|^[[:space:]]*image:[[:space:]]*\(postgres:[^[:space:]]*@sha256:[0-9a-f]*\)[[:space:]]*$|\1|p' "$COMPOSE_FILE" | sed -n '1p')"
if [ -z "$IMG_CLI" ] || [ -z "$IMG_BAO" ] || [ -z "$IMG_PG" ]; then
  echo "image keycloak-config-cli/openbao/postgres (tag@digest) tidak terbaca dari $COMPOSE_FILE" >&2
  exit 1
fi
if [ -z "$IMG_KC_DASAR" ]; then
  echo "image dasar quay.io/keycloak/keycloak (tag@digest) tidak terbaca dari $DOCKERFILE_KC" >&2
  exit 1
fi

# Nilai dari infra/local/.env (mode compose). Variabel lingkungan yang sudah diset menang.
baca_env() { # baca_env <NAMA> [bawaan]
  local nama="$1" nilai="${!1:-}"
  if [ -z "$nilai" ] && [ -f infra/local/.env ]; then
    nilai="$(sed -n "s/^$nama=//p" infra/local/.env | sed -n '1p')"
  fi
  printf '%s' "${nilai:-${2:-}}"
}

VAR_REALM="RS_KC_SMTP_HOST RS_KC_SMTP_PORT RS_KC_SMTP_FROM RS_KC_PASIEN_MOBILE_REDIRECT_URI RS_KC_NAKES_MOBILE_REDIRECT_URI \
RS_KC_BACKOFFICE_BFF_REDIRECT_URI RS_KC_BACKOFFICE_BFF_SECRET RS_KC_PORTAL_BFF_REDIRECT_URI RS_KC_PORTAL_BFF_SECRET \
RS_KC_KORPORAT_BFF_REDIRECT_URI RS_KC_KORPORAT_BFF_SECRET \
RS_KC_EVENT_READER_PASIEN_SECRET RS_KC_EVENT_READER_ADMIN_SECRET RS_KC_EVENT_READER_KORPORAT_SECRET RS_KC_ADMIN_MANAGER_SECRET RS_KC_IDP_WORKER_KORPORAT_SECRET RS_KC_IDP_WORKER_PASIEN_SECRET RS_KC_IDP_WORKER_ADMIN_SECRET \
RS_KC_EVENT_READER_NAKES_SECRET RS_KC_IDP_WORKER_NAKES_SECRET"

acak() { python3 -c 'import secrets; print(secrets.token_urlsafe(32))'; }

# F1/F2/F3 review TD-204, TD-226 (KEPUTUSAN-876/878, KEPUTUSAN-881-884): penjaga penerapan realm. Realm korporat
# tertutup selama impor (korporat.json "enabled": false) dan hanya dibuka pasca-impor yang lulus.
# - pra-impor, sebelum keycloak-config-cli: factory yang dirujuk realm wajib terdaftar, dan realm korporat yang sudah ada
#   ditutup. Bila gagal, impor tidak dijalankan.
# - pasca-impor, sesudah keycloak-config-cli, JUGA bila keycloak-config-cli gagal: setiap realm di realms/*.json wajib sama
#   dengan berkasnya (alur terikat, tanpa override alur klien, identity provider). Yang berbeda ditutup (enabled=false);
#   bila korporat lulus, realm itu dibuka lalu dibaca kembali.
# Langkah yang sama wajib di skrip deploy production (infra/keycloak/README.md, TD-223). Siapa pun yang mengimpor realm
# tanpa pasca-impor meninggalkan realm korporat tertutup (gagal-tertutup).
# Putaran review T1 TD-226 (KEPUTUSAN-888): urutan pra-impor -> keycloak-config-cli -> pasca-impor dikunci eksklusif (flock)
# per Keycloak tujuan (F-3, penerapan bersamaan ke Keycloak compose yang sama); sesudah pra-impor lulus, trap EXIT/INT/TERM
# menjalankan `pasca-impor --impor-gagal` bila pasca-impor belum selesai (F-2); keycloak-config-cli yang gagal juga
# memakai mode itu, yang hanya memeriksa dan menutup, tidak pernah membuka (F-4).
penjaga_realm() { # penjaga_realm pra-impor | pasca-impor [--impor-gagal]
  python3 -I -B infra/keycloak/test/keycloak_deploy_guard.py "$@"
}
kunci_realm() { # kunci_realm: kunci eksklusif penerapan realm ke KC_CHECK_BASE_URL (tunggu paling lama 15 menit)
  local berkas
  berkas="${TMPDIR:-/tmp}/rs-keycloak-realm-$(printf '%s' "$KC_CHECK_BASE_URL" | tr -c 'A-Za-z0-9' '_').lock"
  exec 9>"$berkas"
  if ! flock -x -w 900 9; then
    echo "GAGAL: penerapan realm lain ke $KC_CHECK_BASE_URL masih berjalan (kunci $berkas)" >&2
    exit 1
  fi
}
lepas_kunci_realm() {
  flock -u 9
  exec 9>&-
}
terapkan_pra() { # pra-impor di bawah kunci; sesudah lulus, trap menjamin pasca-impor
  kunci_realm
  penjaga_realm pra-impor
  PASCA_PERLU=1
}
terapkan_pasca() { # pasca-impor biasa (boleh membuka korporat); trap tidak lagi diperlukan sesudah selesai
  local hasil=0
  penjaga_realm pasca-impor || hasil=$?
  PASCA_PERLU=""
  lepas_kunci_realm
  return "$hasil"
}
gagal_impor() { # gagal_impor: keycloak-config-cli gagal; periksa dan tutup tanpa pernah membuka (F-4)
  echo "GAGAL: keycloak-config-cli gagal; log terakhir:" >&2
  tail -n 30 "$KERJA/config-cli.log" >&2
  penjaga_realm pasca-impor --impor-gagal || true
  PASCA_PERLU=""
  exit 1
}

if [ "$MODE" = "compose" ]; then
  COMPOSE=(docker compose -f "$COMPOSE_FILE")
  KC="$("${COMPOSE[@]}" ps -q keycloak 2>/dev/null || true)"
  # Kontainer bantu berbagi namespace jaringan kontainer Keycloak compose.
  NS="$KC"
  if [ -z "$KC" ]; then
    echo "GAGAL: Keycloak compose tidak berjalan. Jalankan dulu:" >&2
    echo "  docker compose -f $COMPOSE_FILE up -d --wait" >&2
    exit 1
  fi
  SEHAT="$(docker inspect -f '{{.State.Health.Status}}' "$KC" 2>/dev/null || true)"
  if [ "$SEHAT" != "healthy" ]; then
    echo "GAGAL: Keycloak compose belum sehat (status: ${SEHAT:-tidak diketahui})" >&2
    exit 1
  fi
  export KC_CHECK_BASE_URL="http://127.0.0.1:$(baca_env KEYCLOAK_PORT 18081)"
  KC_CHECK_ADMIN_USER="$(baca_env KEYCLOAK_ADMIN_USER)"
  KC_CHECK_ADMIN_PASSWORD="$(baca_env KEYCLOAK_ADMIN_PASSWORD)"
  export KC_CHECK_ADMIN_USER KC_CHECK_ADMIN_PASSWORD
  for v in $VAR_REALM; do
    nilai="$(baca_env "$v")"
    if [ -z "$nilai" ]; then
      echo "GAGAL: $v belum diisi (infra/local/.env, lihat .env.example)" >&2
      exit 1
    fi
    export "$v=$nilai"
  done
  echo "==> pra-impor: factory yang dirujuk realm terdaftar di Keycloak compose"
  terapkan_pra
  echo "==> menerapkan realm ke Keycloak compose (keycloak-config-cli)"
  if ! "${COMPOSE[@]}" --profile alat run --rm --no-deps keycloak-config >"$KERJA/config-cli.log" 2>&1; then
    gagal_impor
  fi
  echo "==> pasca-impor: setiap realm sama dengan berkasnya; realm korporat dibuka hanya bila lulus"
  terapkan_pasca
else
  KC_EPHEMERAL="rs-kc-ephemeral-$$-$RANDOM"
  KC="$KC_EPHEMERAL"
  # Pemilik namespace jaringan: PostgreSQL basis data Keycloak (image terkunci hanya `start --optimized` dengan
  # KC_DB=postgres, KEPUTUSAN-792). Keycloak dan semua kontainer bantu bergabung ke namespace itu.
  PG_EPHEMERAL="rs-kc-pg-$$-$RANDOM"
  NS="$PG_EPHEMERAL"
  export KC_CHECK_ADMIN_USER="admin-uji"
  KC_CHECK_ADMIN_PASSWORD="$(acak)"
  export KC_CHECK_ADMIN_PASSWORD
  export RS_KC_SMTP_HOST="email-relay" RS_KC_SMTP_PORT="2525" RS_KC_SMTP_FROM="noreply@uji.invalid"
  export RS_KC_PASIEN_MOBILE_REDIRECT_URI="id.ruangsehat.pasien.dev:/oauth2redirect"
  # Realm nakes (EN-17): klien publik aplikasi tenaga kesehatan; nilai uji, skema aplikasi final ditetapkan repo mobile.
  export RS_KC_NAKES_MOBILE_REDIRECT_URI="id.ruangsehat.nakes.dev:/oauth2redirect"
  export RS_KC_BACKOFFICE_BFF_REDIRECT_URI="http://127.0.0.1:3000/auth/callback"
  export RS_KC_PORTAL_BFF_REDIRECT_URI="http://127.0.0.1:3001/auth/callback"
  export RS_KC_KORPORAT_BFF_REDIRECT_URI="http://127.0.0.1:3002/auth/callback"
  RS_KC_KORPORAT_BFF_SECRET="$(acak)"
  RS_KC_EVENT_READER_KORPORAT_SECRET="$(acak)"
  export RS_KC_KORPORAT_BFF_SECRET RS_KC_EVENT_READER_KORPORAT_SECRET
  RS_KC_BACKOFFICE_BFF_SECRET="$(acak)"
  RS_KC_PORTAL_BFF_SECRET="$(acak)"
  # Klien layanan pengambil event rs-backend worker (F1-T34), satu rahasia per realm.
  RS_KC_EVENT_READER_PASIEN_SECRET="$(acak)"
  RS_KC_EVENT_READER_ADMIN_SECRET="$(acak)"
  # Klien layanan pengelola pengguna admin (F1-T65, US-208).
  RS_KC_ADMIN_MANAGER_SECRET="$(acak)"
  export RS_KC_BACKOFFICE_BFF_SECRET RS_KC_PORTAL_BFF_SECRET RS_KC_EVENT_READER_PASIEN_SECRET RS_KC_EVENT_READER_ADMIN_SECRET
  export RS_KC_ADMIN_MANAGER_SECRET
  # Klien layanan worker IdP realm korporat (ADR-030, CR-026): manage-users, rahasia KV OpenBao worker.
  RS_KC_IDP_WORKER_KORPORAT_SECRET="$(acak)"
  # Idem realm pasien (F1-T50/F1-T51, KEPUTUSAN-495): menggantikan klien registrar (TD-30).
  RS_KC_IDP_WORKER_PASIEN_SECRET="$(acak)"
  # Idem realm admin (US-208 TD-102, ADR-030 langkah 5): undangan dan penonaktifan admin dari backoffice.
  RS_KC_IDP_WORKER_ADMIN_SECRET="$(acak)"
  export RS_KC_IDP_WORKER_KORPORAT_SECRET RS_KC_IDP_WORKER_PASIEN_SECRET RS_KC_IDP_WORKER_ADMIN_SECRET
  # Realm nakes (EN-17): pengambil event dan worker IdP (pendaftaran tenaga kesehatan US-202 lewat worker, ADR-030).
  RS_KC_EVENT_READER_NAKES_SECRET="$(acak)"
  RS_KC_IDP_WORKER_NAKES_SECRET="$(acak)"
  export RS_KC_EVENT_READER_NAKES_SECRET RS_KC_IDP_WORKER_NAKES_SECRET
  for alat in cargo openssl; do
    if ! command -v "$alat" >/dev/null 2>&1; then
      echo "$alat tidak ditemukan di PATH (mode ephemeral: relay email F1-T36)" >&2
      exit 1
    fi
  done
  echo "==> membangun relay (cargo build -p rs-backend)"
  if ! cargo build --quiet --locked -p rs-backend --bin rs-backend; then
    echo "GAGAL: build rs-backend gagal" >&2
    exit 1
  fi
  RELAY_BIN="${CARGO_TARGET_DIR:-$ROOT/target}/debug/rs-backend"
  case "$RELAY_BIN" in /*) ;; *) RELAY_BIN="$ROOT/$RELAY_BIN" ;; esac
  echo "==> CA uji dan sertifikat relay/tiruan SES (openssl, berlaku 1 hari)"
  PKI="$KERJA/pki"
  mkdir -p "$PKI"
  SES_P12_PASSWORD="$(acak)"
  export SES_P12_PASSWORD
  if ! (
    cd "$PKI"
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ca.key -out ca.pem -days 1 \
      -subj /CN=rs-uji-ca -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign
    for nama in relay:DNS:email-relay otprelay:DNS:otp-relay ses:IP:127.0.0.1; do
      berkas="${nama%%:*}"
      printf 'subjectAltName=%s\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n' \
        "${nama#*:}" >"$berkas.ext"
      openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$berkas.key" -out "$berkas.csr" \
        -subj "/CN=$berkas-uji"
      openssl x509 -req -in "$berkas.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -out "$berkas.pem" -days 1 \
        -extfile "$berkas.ext"
    done
    openssl pkcs12 -export -in ses.pem -inkey ses.key -out ses.p12 -passout env:SES_P12_PASSWORD
    rm -f ca.key ./*.csr
    chmod 644 ca.pem
  ) >"$KERJA/pki.log" 2>&1; then
    echo "GAGAL: pembuatan CA uji gagal; log:" >&2
    cat "$KERJA/pki.log" >&2
    exit 1
  fi
  echo "==> membangun image Keycloak kustom (infra/keycloak/Dockerfile)"
  # Dirujuk lewat ID image hasil build (sha256), bukan tag: build paralel dari worktree lain tidak dapat menimpanya.
  if ! docker build --iidfile "$KERJA/kc-image.id" -f "$DOCKERFILE_KC" "$ROOT/infra/keycloak" >"$KERJA/kc-build.log" 2>&1; then
    echo "GAGAL: build image Keycloak kustom gagal; log terakhir:" >&2
    tail -n 40 "$KERJA/kc-build.log" >&2
    exit 1
  fi
  IMG_KC="$(cat "$KERJA/kc-image.id")"
  echo "==> isi image Keycloak kustom"
  # Provider terpasang dan tercatat di build; seluruh /opt/keycloak kecuali data/ tidak dapat ditulis, diganti nama,
  # atau ditambah pengguna keycloak (KEPUTUSAN-792); opsi build basis data dan kesehatan dibakukan (`kc.sh show-config`,
  # "(Persisted)").
  if ! docker run --rm --network none --entrypoint sh "$IMG_KC" -euc '
    k=/opt/keycloak
    [ "$(id -u)" = 1000 ] || { echo "pengguna bukan uid 1000" >&2; exit 1; }
    [ -f $k/providers/rs-wa-otp.jar ] || { echo "JAR provider tidak ada" >&2; exit 1; }
    for d in $k/themes/ruang-sehat/login $k/themes/ruang-sehat-korporat/login $k/themes/ruang-sehat-pasien/login $k/themes/ruang-sehat-admin/login; do
      [ -d "$d" ] || { echo "tema tidak ada: $d" >&2; exit 1; }
    done
    tulis="$(find $k -path $k/data -prune -o -writable -print)"
    [ -z "$tulis" ] || { echo "dapat ditulis: $tulis" >&2; exit 1; }
    [ -w $k/data ] || { echo "data/ tidak dapat ditulis" >&2; exit 1; }
    for f in $k/providers/rs-wa-otp.jar $k/conf/keycloak.conf $k/themes/ruang-sehat/login/theme.properties \
      $k/providers/.uji-tulis $k/conf/.uji-tulis $k/themes/.uji-tulis $k/.uji-tulis; do
      if touch "$f" 2>/dev/null; then echo "$f dapat ditulis" >&2; exit 1; fi
    done
    for d in providers conf themes/ruang-sehat lib bin; do
      if mv "$k/$d" "$k/$d.uji" 2>/dev/null; then echo "$d dapat diganti nama" >&2; exit 1; fi
      [ -d "$k/$d" ] || { echo "$d hilang sesudah uji ganti nama" >&2; exit 1; }
    done
    konfig="$($k/bin/kc.sh show-config 2>/dev/null)"
    for baris in "kc.db =  postgres (Persisted)" "kc.health-enabled =  true (Persisted)" "kc.optimized =  true (Persisted)"; do
      printf "%s\n" "$konfig" | grep -qF "$baris" || { echo "show-config tanpa: $baris" >&2; exit 1; }
    done
    printf "%s\n" "$konfig" | grep -qE "kc\.provider\.file\.rs-wa-otp\.jar\.last-modified = +[0-9]+ \(Persisted\)" ||
      { echo "provider tidak tercatat di build" >&2; exit 1; }
    # Opsi HTTP, hostname, dan proxy hanya argumen saat start, tidak pernah dibakukan di build (catatan N1 review
    # ulang A32-T2; test teks web/scripts/keycloak-image.test.ts menjaga keycloak.conf).
    if printf "%s\n" "$konfig" | grep -E "kc\.(http|https|hostname|proxy)(-[a-z0-9.-]*)? = .*\(Persisted\)" >&2; then
      echo "opsi HTTP/hostname/proxy dibakukan di build" >&2; exit 1
    fi
  ' >"$KERJA/kc-image-isi.log" 2>&1; then
    echo "GAGAL: isi image Keycloak kustom di luar acuan:" >&2
    cat "$KERJA/kc-image-isi.log" >&2
    exit 1
  fi
  # Rahasia otp-relay dan autentikator rs-wa-otp-form (A32-T4, KEPUTUSAN-793): token pembawa dan K_host sama di
  # kedua sisi; kode tetap acak per run (pengirim static, DEPLOY_ENV=local), bukan contoh terbitan A1B2C3.
  KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN="$(acak)"
  KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY="$(python3 -c 'import base64, secrets; print(base64.b64encode(secrets.token_bytes(32)).decode())')"
  OTP_STATIC_CODE="$(python3 -c 'import secrets, string; a = string.ascii_uppercase + string.digits; print("".join(secrets.choice(a) for _ in range(6)))')"
  export KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY OTP_STATIC_CODE
  echo "==> PostgreSQL basis data Keycloak sekali pakai ($IMG_PG)"
  KC_DB_PASSWORD="$(acak)"
  export KC_DB_PASSWORD
  # Pemilik namespace jaringan: port Keycloak dipublikasikan di sini; `email-relay` diarahkan ke 127.0.0.1 namespace.
  POSTGRES_PASSWORD="$KC_DB_PASSWORD" docker run -d --name "$PG_EPHEMERAL" -p 127.0.0.1::8080 \
    --add-host email-relay:127.0.0.1 --add-host otp-relay:127.0.0.1 -e POSTGRES_PASSWORD -e POSTGRES_USER=keycloak -e POSTGRES_DB=keycloak \
    "$IMG_PG" -c listen_addresses=127.0.0.1 >/dev/null
  siap=""
  for _ in $(seq 1 60); do
    if docker exec "$PG_EPHEMERAL" pg_isready -h 127.0.0.1 -U keycloak -d keycloak >/dev/null 2>&1; then
      siap=1
      break
    fi
    sleep 1
  done
  if [ -z "$siap" ]; then
    echo "GAGAL: PostgreSQL Keycloak ephemeral tidak siap" >&2
    docker logs --tail 20 "$PG_EPHEMERAL" >&2 || true
    exit 1
  fi
  echo "==> Keycloak ephemeral ($IMG_KC, start --optimized)"
  # Nilai rahasia diteruskan lewat `-e NAMA` (diambil dari lingkungan), tidak muncul di argumen proses.
  # CA uji dipercaya lewat conf/truststores, tls-hostname-verifier tetap DEFAULT (KEPUTUSAN-231, SRC-301).
  # HTTP dan hostname-strict=false hanya di sini dan di compose lokal, tidak dibakukan di image (KEPUTUSAN-792).
  KC_BOOTSTRAP_ADMIN_USERNAME="$KC_CHECK_ADMIN_USER" KC_BOOTSTRAP_ADMIN_PASSWORD="$KC_CHECK_ADMIN_PASSWORD" \
    docker run -d --name "$KC" --network "container:$NS" \
    -e KC_BOOTSTRAP_ADMIN_USERNAME -e KC_BOOTSTRAP_ADMIN_PASSWORD \
    -e KC_DB_URL=jdbc:postgresql://127.0.0.1:5432/keycloak -e KC_DB_USERNAME=keycloak -e KC_DB_PASSWORD \
    -e KC_TRUSTSTORE_PATHS=/opt/keycloak/conf/truststores \
    -e RS_KC_KORPORAT_DAFTAR_URL=http://127.0.0.1:3002/daftar \
    -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__DEPLOY_ENV=local \
    -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_URL="https://otp-relay:$OTP_RELAY_PORT/otp/v1/challenges" \
    -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_CA_FILE=/opt/keycloak/conf/truststores/rs-uji-ca.pem \
    -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY \
    -e KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY_ID=uji-1 ${KC_EKSTRA[@]+"${KC_EKSTRA[@]}"} \
    -v "$PKI/ca.pem:/opt/keycloak/conf/truststores/rs-uji-ca.pem:ro" \
    "$IMG_KC" start --optimized --http-enabled=true --hostname-strict=false >/dev/null
  PORT="$(docker port "$NS" 8080/tcp | sed -n 's/^127\.0\.0\.1:\([0-9]*\)$/\1/p' | sed -n '1p')"
  if [ -z "$PORT" ]; then
    echo "GAGAL: port Keycloak ephemeral tidak terbaca" >&2
    exit 1
  fi
  export KC_CHECK_BASE_URL="http://127.0.0.1:$PORT"
  if ! python3 - "$KC_CHECK_BASE_URL" <<'PY'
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
  then
    echo "GAGAL: Keycloak ephemeral tidak siap dalam 240 detik; log terakhir:" >&2
    docker logs --tail 30 "$KC" >&2 || true
    exit 1
  fi
  echo "==> pra-impor: factory yang dirujuk realm terdaftar di Keycloak ephemeral"
  terapkan_pra
  echo "==> menerapkan realm (keycloak-config-cli $IMG_CLI)"
  # shellcheck disable=SC2086 # daftar nama variabel sengaja dipecah menjadi beberapa -e
  if ! KEYCLOAK_USER="$KC_CHECK_ADMIN_USER" KEYCLOAK_PASSWORD="$KC_CHECK_ADMIN_PASSWORD" \
    docker run --rm --network "container:$NS" \
    -v "$ROOT/infra/keycloak/realms:/config:ro" \
    -e KEYCLOAK_URL=http://127.0.0.1:8080 -e KEYCLOAK_USER -e KEYCLOAK_PASSWORD \
    -e KEYCLOAK_AVAILABILITYCHECK_ENABLED=true -e KEYCLOAK_AVAILABILITYCHECK_TIMEOUT=120s \
    -e 'IMPORT_FILES_LOCATIONS=/config/*.json' -e IMPORT_VARSUBSTITUTION_ENABLED=true -e IMPORT_CACHE_ENABLED=false \
    $(for v in $VAR_REALM; do printf -- '-e %s ' "$v"; done) \
    "$IMG_CLI" >"$KERJA/config-cli.log" 2>&1; then
    gagal_impor
  fi
  echo "==> pasca-impor: setiap realm sama dengan berkasnya; realm korporat dibuka hanya bila lulus"
  terapkan_pasca
fi

tunggu_log() { # tunggu_log <kontainer> <teks> <detik>
  local i
  for i in $(seq 1 "$3"); do
    if docker logs "$1" 2>&1 | grep -q "$2"; then
      return 0
    fi
    if [ "$(docker inspect -f '{{.State.Running}}' "$1" 2>/dev/null || true)" != "true" ]; then
      return 1
    fi
    sleep 1
  done
  return 1
}

if [ "$MODE" = "compose" ]; then
  # Keycloak compose tidak memuat CA uji relay; email diuji lewat penangkap SMTP tanpa TLS (fixture realm
  # sementara di keycloak_check.py). Jalur relay end-to-end hanya di mode ephemeral.
  echo "==> penangkap SMTP uji (namespace jaringan Keycloak, 127.0.0.1:$SINK_PORT)"
  SINK="rs-kc-smtp-sink-$$-$RANDOM"
  docker run -d --name "$SINK" --network "container:$NS" \
    -v "$ROOT/infra/keycloak/test/SmtpSink.java:/sink/SmtpSink.java:ro" \
    --entrypoint java "$IMG_KC_DASAR" /sink/SmtpSink.java "$SINK_PORT" /tmp/mail >/dev/null
  if ! tunggu_log "$SINK" "smtp-sink siap" 60; then
    echo "GAGAL: penangkap SMTP uji tidak siap" >&2
    docker logs --tail 20 "$SINK" >&2 || true
    exit 1
  fi
  export KC_CHECK_EMAIL_MODE=sink
  # Kode WhatsApp realm korporat (TD-200, KEPUTUSAN-869): otp-relay compose (profil `otp`) dengan kode tetap dari
  # infra/local/.env; token pembawa dan K_host dibaca dari volume Keycloak hanya untuk memeriksa log tidak memuatnya.
  OTP_RELAY_C="$("${COMPOSE[@]}" ps -q otp-relay 2>/dev/null || true)"
  PG_APP_C="$("${COMPOSE[@]}" ps -q postgres-app 2>/dev/null || true)"
  KC_CHECK_OTP_CODE="$(baca_env OTP_STATIC_CODE)"
  if [ -z "$OTP_RELAY_C" ] || [ "$(docker inspect -f '{{.State.Health.Status}}' "$OTP_RELAY_C" 2>/dev/null || true)" != "healthy" ]; then
    echo "GAGAL: otp-relay compose tidak berjalan/sehat (skenario kode WhatsApp korporat). Jalankan dulu:" >&2
    echo "  cargo build -p rs-backend --bin rs-backend && docker compose -f $COMPOSE_FILE --profile otp up -d --wait" >&2
    exit 1
  fi
  if ! printf '%s' "$KC_CHECK_OTP_CODE" | grep -Eq '^[A-Z0-9]{6}$'; then
    echo "GAGAL: OTP_STATIC_CODE (6 karakter A-Z0-9) belum diisi di infra/local/.env" >&2
    exit 1
  fi
  if [ -z "$PG_APP_C" ]; then
    echo "GAGAL: postgres-app compose tidak berjalan" >&2
    exit 1
  fi
  KC_CHECK_OTP_TOKEN="$(docker exec "$KC" cat /run/rs-otp-relay/relay-token)"
  KC_CHECK_OTP_MAC_KEY="$(docker exec "$KC" cat /run/rs-otp-relay/mac-key)"
  export KC_CHECK_OTP_CODE KC_CHECK_OTP_TOKEN KC_CHECK_OTP_MAC_KEY KC_CHECK_KC_CONTAINER="$KC" \
    KC_CHECK_OTP_RELAY_CONTAINER="$OTP_RELAY_C" KC_CHECK_PG_CONTAINER="$PG_APP_C"
else
  UJI_UID="$(id -u):$(id -g)"
  # Kunci akses contoh fiktif dari dokumentasi AWS (bukan rahasia); tidak pernah dikirim ke AWS.
  export SES_TIRUAN_KEY_ID="AKIAIOSFODNN7EXAMPLE" SES_TIRUAN_SECRET="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
  echo "==> OpenBao dev sekali pakai (kunci SES relay di KV, namespace jaringan Keycloak)"
  BAO="rs-kc-openbao-$$-$RANDOM"
  BAO_TOKEN="$(acak)"
  export BAO_TOKEN
  BAO_DEV_ROOT_TOKEN_ID="$BAO_TOKEN" docker run -d --name "$BAO" --network "container:$NS" --cap-add IPC_LOCK \
    -e BAO_DEV_ROOT_TOKEN_ID -e BAO_DEV_LISTEN_ADDRESS=127.0.0.1:8200 "$IMG_BAO" server -dev >/dev/null
  siap=""
  for _ in $(seq 1 60); do
    if docker exec -e BAO_ADDR=http://127.0.0.1:8200 "$BAO" bao status >/dev/null 2>&1; then
      siap=1
      break
    fi
    sleep 1
  done
  if [ -z "$siap" ] || ! docker exec -e BAO_ADDR=http://127.0.0.1:8200 -e BAO_TOKEN -e SES_TIRUAN_KEY_ID -e SES_TIRUAN_SECRET \
    -e OTP_BEARER="$KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN" -e OTP_MAC_KEY="$KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY" \
    "$BAO" sh -c 'bao kv put secret/ruang-sehat/ses/email-relay access_key_id="$SES_TIRUAN_KEY_ID" secret_access_key="$SES_TIRUAN_SECRET" &&
      bao kv put secret/ruang-sehat/otp-relay bearer="$OTP_BEARER" mac_key="$OTP_MAC_KEY" mac_key_id=uji-1' \
    >/dev/null; then
    echo "GAGAL: OpenBao dev tidak siap atau kunci SES tidak tertulis" >&2
    docker logs --tail 20 "$BAO" >&2 || true
    exit 1
  fi
  echo "==> tiruan SES HTTPS (namespace jaringan Keycloak, 127.0.0.1:$SES_PORT)"
  SINK="rs-kc-ses-tiruan-$$-$RANDOM"
  SES_TIRUAN_P12_PASSWORD="$SES_P12_PASSWORD" docker run -d --name "$SINK" --network "container:$NS" --user "$UJI_UID" \
    -e SES_TIRUAN_P12_PASSWORD -e SES_TIRUAN_KEY_ID -e SES_TIRUAN_SECRET \
    -v "$ROOT/infra/keycloak/test/SesTiruan.java:/t/SesTiruan.java:ro" -v "$PKI:/pki:ro" \
    --entrypoint java "$IMG_KC_DASAR" /t/SesTiruan.java "$SES_PORT" /pki/ses.p12 /tmp/mail /tmp/ses-json >/dev/null
  if ! tunggu_log "$SINK" "ses-tiruan siap" 60; then
    echo "GAGAL: tiruan SES tidak siap" >&2
    docker logs --tail 20 "$SINK" >&2 || true
    exit 1
  fi
  # Batas per penerima dinaikkan untuk harness: satu user uji menerima banyak email, dan pesan di atas batas
  # dibalas 250 lalu dibuang (ADR-026 butir 4) sehingga kegagalan SES tidak lagi terlihat. Perilaku batas laju
  # diuji di crates/email-relay/tests/relay_smtp.rs.
  echo "==> relay email (rs-backend email-relay, namespace jaringan Keycloak, 127.0.0.1:$RS_KC_SMTP_PORT)"
  RELAY="rs-kc-email-relay-$$-$RANDOM"
  OPENBAO_TOKEN="$BAO_TOKEN" docker run -d --name "$RELAY" --network "container:$NS" --user "$UJI_UID" \
    -v "$RELAY_BIN:/relay/rs-backend:ro" -v "$PKI:/pki:ro" \
    -e LOG_LEVEL=info -e DEPLOY_ENV=local -e EMAIL_RELAY_BIND="127.0.0.1:$RS_KC_SMTP_PORT" \
    -e EMAIL_RELAY_TLS_CERT_FILE=/pki/relay.pem -e EMAIL_RELAY_TLS_KEY_FILE=/pki/relay.key \
    -e EMAIL_RELAY_ALLOWED_FROM="$RS_KC_SMTP_FROM" -e SES_CONFIGURATION_SET=rs-keycloak-uji \
    -e EMAIL_RELAY_PER_RECIPIENT_PER_HOUR=1000 \
    -e SES_LOCAL_ENDPOINT="https://127.0.0.1:$SES_PORT" -e SES_CA_FILE=/pki/ca.pem \
    -e OPENBAO_ADDR=http://127.0.0.1:8200 -e OPENBAO_TOKEN \
    -e SES_CREDENTIALS_KV_PATH=ruang-sehat/ses/email-relay \
    --entrypoint /relay/rs-backend "$IMG_PG" email-relay >/dev/null
  if ! tunggu_log "$RELAY" "relay_listening" 60; then
    echo "GAGAL: relay email tidak siap; log:" >&2
    docker logs --tail 20 "$RELAY" >&2 || true
    exit 1
  fi
  # otp-relay (A32-T3) untuk autentikator rs-wa-otp-form (A32-T4): pengirim static, kode tetap acak per run.
  echo "==> otp-relay (rs-backend otp-relay, namespace jaringan Keycloak, otp-relay:$OTP_RELAY_PORT)"
  OTP_RELAY="rs-kc-otp-relay-$$-$RANDOM"
  OPENBAO_TOKEN="$BAO_TOKEN" docker run -d --name "$OTP_RELAY" --network "container:$NS" --user "$UJI_UID" \
    -v "$RELAY_BIN:/relay/rs-backend:ro" -v "$PKI:/pki:ro" \
    -e LOG_LEVEL=info -e DEPLOY_ENV=local -e OTP_SENDER=static -e OTP_STATIC_CODE ${RELAY_EKSTRA[@]+"${RELAY_EKSTRA[@]}"} \
    -e OTP_RELAY_BIND="127.0.0.1:$OTP_RELAY_PORT" -e OTP_RELAY_GLOBAL_PER_MINUTE=1000 \
    -e OTP_RELAY_TLS_CERT_FILE=/pki/otprelay.pem -e OTP_RELAY_TLS_KEY_FILE=/pki/otprelay.key \
    -e OPENBAO_ADDR=http://127.0.0.1:8200 -e OPENBAO_TOKEN -e OTP_RELAY_KV_PATH=ruang-sehat/otp-relay \
    --entrypoint /relay/rs-backend "$IMG_PG" otp-relay >/dev/null
  if ! tunggu_log "$OTP_RELAY" "mfa_relay_started" 60; then
    echo "GAGAL: otp-relay tidak siap; log:" >&2
    docker logs --tail 20 "$OTP_RELAY" >&2 || true
    exit 1
  fi
  export KC_CHECK_EMAIL_MODE=relay KC_CHECK_RELAY_CONTAINER="$RELAY" KC_CHECK_KC_CONTAINER="$KC" \
    KC_CHECK_SES_CONFIG_SET=rs-keycloak-uji KC_CHECK_OTP_RELAY_CONTAINER="$OTP_RELAY" KC_CHECK_PG_CONTAINER="$PG_EPHEMERAL" \
    KC_CHECK_OTP_CODE="$OTP_STATIC_CODE" KC_CHECK_OTP_TOKEN="$KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__RELAY_TOKEN" \
    KC_CHECK_OTP_MAC_KEY="$KC_SPI_AUTHENTICATOR__RS_WA_OTP_FORM__MAC_KEY"
fi

export KC_CHECK_SINK_CONTAINER="$SINK" KC_CHECK_SINK_PORT="$SINK_PORT"
# Review keamanan TD-200 T1 (KEPUTUSAN-871): kedua mode mewajibkan skenario kode WhatsApp korporat (python keluar 2 bila
# kode tetap tidak diteruskan), ditambah batas bawah jumlah LULUS per mode (run 2026-12-03/04: ephemeral 1231,
# compose 1178; batas diberi ruang untuk perubahan kecil, dinaikkan bila skenario bertambah). TD-204 (KEPUTUSAN-878):
# dinaikkan dari run hijau 2026-12-04 (ephemeral 1317, compose 1264). EN-17 (realm nakes): ephemeral dinaikkan dari run
# hijau 2026-12-13 (2716 lulus, empat realm); compose belum diukur ulang dengan realm nakes.
export KC_CHECK_WA_WAJIB=1
# TD-1920: mode ephemeral (keluar) juga menjalankan test Rust job worker IdP `idp_list_sessions`/`idp_end_session` terhadap
# Keycloak ini (apps/rs-backend/tests/identity_session_keycloak.rs lewat scripts/db-ephemeral.sh, dipanggil skenario worker
# IdP realm pasien di keycloak_check.py dengan URL, secret worker, dan ID sesi sebagai variabel lingkungan RS_KC_E2E_*).
if [ "$MODE" = "ephemeral" ] && [ "$KC_CHECK_WA_MODE" = "outbound" ]; then
  export KC_CHECK_RUST_SESI=1
fi
if [ "$KC_CHECK_WA_MODE" = "reverse" ]; then
  # TD-772: hanya skenario reverse korporat dan pasien; batas bawah = run hijau pertama 2026-12-19 (86 lulus).
  export KC_CHECK_MIN_LULUS=86
elif [ "$MODE" = "ephemeral" ]; then
  export KC_CHECK_MIN_LULUS=2650
else
  export KC_CHECK_MIN_LULUS=1250
fi
if [ -n "$RINCI" ]; then export KC_CHECK_RINCI=1; fi
if [ "$KC_CHECK_WA_MODE" = "reverse" ]; then
  echo "==> test verifikasi WhatsApp mode reverse realm korporat dan pasien (ADR-037)"
else
  echo "==> test realm pasien, admin, korporat, dan nakes"
fi
python3 -I -B infra/keycloak/test/keycloak_check.py
