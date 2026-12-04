#!/usr/bin/env bash
# Membangun dan menguji provider Keycloak (A32-T1, ADR-032 butir 1) di image Maven ber-digest dengan daftar checksum
# terkunci (ADR-035, KEPUTUSAN-773). Artefak diunduh lewat mirror Google Maven Central ber-ID central (KEPUTUSAN-861).
# Tanpa langkah lewati.
#
# Pemakaian: keycloak-provider-check.sh [direktori-modul]
# Variabel khusus uji negatif (scripts/test/test-keycloak-provider.sh), tidak dipakai verify:
#   RS_KCP_REPO_OUT  direktori host kosong; repositori lokal disalin ke sana sesudah build lulus.
#   RS_KCP_REPO_IN   direktori host berisi repositori lokal; build berjalan offline tanpa jaringan dari salinannya.
#   RS_KCP_ONLINE=1  bersama RS_KCP_REPO_IN: tetap online (artefak di luar benih diunduh lalu diperiksa daftar).
#   RS_KCP_FROM_ROOT=1  mvn dijalankan dari / dengan -f, membuktikan basedir daftar tidak bergantung direktori kerja.
# Artefak dari repositori lokal tetap diperiksa terhadap daftar (post-processor berlaku atas semua hasil, ADR-035).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODUL="$(cd "${1:-$ROOT/infra/keycloak/providers/rs-wa-otp}" && pwd)"
DAFTAR="$MODUL/.mvn/checksums/checksums-central.sha512"
KONFIG="$MODUL/.mvn/maven.config"
IMG="maven:3.9.16-eclipse-temurin-21-noble@sha256:99e61abcff91a9b1333463bd8451fb18495d6eba9250ac66a338b518f8278320"

gagal() {
  echo "GAGAL: $1" >&2
  exit 1
}

command -v docker >/dev/null 2>&1 || gagal "docker tidak ditemukan"
command -v python3 >/dev/null 2>&1 || gagal "python3 tidak ditemukan"
for f in "$MODUL/pom.xml" "$KONFIG"; do
  [ -f "$f" ] || gagal "berkas tidak ada: $f"
done
# Daftar yang hilang tidak ditolak di sini: Maven sendiri yang wajib menolaknya (uji negatif "daftar dihapus").
if [ -e "$DAFTAR" ]; then
  # Resolver hanya memperingatkan baris salah bentuk dan path ganda (baris terakhir menang); di sini keduanya galat.
  python3 -I - "$DAFTAR" <<'PY' || gagal "daftar checksum tidak valid"
import re, sys
path = []
for b in open(sys.argv[1], encoding="utf-8").read().splitlines():
    m = re.fullmatch(r"[0-9a-f]{128}  ([A-Za-z0-9_][A-Za-z0-9._+/-]*)", b)
    if not m or ".." in m.group(1) or "SNAPSHOT" in m.group(1):
        sys.exit("baris tidak valid")
    path.append(m.group(1))
if len(path) != len(set(path)):
    sys.exit("path ganda")
PY
fi

# Berkas .mvn lain (extensions.xml, jvm.config) dapat melumpuhkan kunci: hanya dua berkas ini yang boleh ada.
isi="$(cd "$MODUL/.mvn" && find . ! -type d | LC_ALL=C sort)"
case "$isi" in
  "./checksums/checksums-central.sha512
./maven.config" | "./maven.config") ;;
  *) gagal "isi .mvn di luar acuan" ;;
esac

# maven.config harus persis: satu pengaturan hilang atau record=true melumpuhkan kunci.
diff - "$KONFIG" <<'EOF' >/dev/null || gagal "maven.config berbeda dari acuan"
-Daether.trustedChecksumsSource.summaryFile=true
-Daether.trustedChecksumsSource.summaryFile.basedir=${session.rootDirectory}/.mvn/checksums
-Daether.artifactResolver.postProcessor.trustedChecksums=true
-Daether.artifactResolver.postProcessor.trustedChecksums.checksumAlgorithms=SHA-512
-Daether.artifactResolver.postProcessor.trustedChecksums.failIfMissing=true
-Daether.artifactResolver.postProcessor.trustedChecksums.snapshots=true
-Daether.artifactResolver.postProcessor.trustedChecksums.scope=all
EOF

jaringan=(--network bridge)
volume=(-v "$MODUL:/src:ro" -v "$ROOT/crates/phone-id/vectors:/vektor:ro" -v "$ROOT/crates/otp-relay/vectors:/vektor-mac:ro")
offline=""
if [ -n "${RS_KCP_REPO_IN:-}" ]; then
  [ -d "$RS_KCP_REPO_IN" ] || gagal "RS_KCP_REPO_IN bukan direktori"
  volume+=(-v "$(cd "$RS_KCP_REPO_IN" && pwd):/repo-in:ro")
  if [ "${RS_KCP_ONLINE:-}" != 1 ]; then
    jaringan=(--network none)
    offline="-o"
  fi
fi
if [ -n "${RS_KCP_REPO_OUT:-}" ]; then
  [ -d "$RS_KCP_REPO_OUT" ] || gagal "RS_KCP_REPO_OUT bukan direktori"
  volume+=(-v "$(cd "$RS_KCP_REPO_OUT" && pwd):/repo-out")
fi

# Salinan kerja dan repositori lokal hidup di dalam kontainer dan ikut terbuang, termasuk saat gagal.
docker run --rm "${jaringan[@]}" --user "$(id -u):$(id -g)" -e HOME=/tmp \
  -e OFFLINE="$offline" -e FROM_ROOT="${RS_KCP_FROM_ROOT:-}" "${volume[@]}" \
  --entrypoint sh "$IMG" -euc '
    unset MAVEN_OPTS MAVEN_ARGS MAVEN_CONFIG JAVA_TOOL_OPTIONS
    cp -r /src /tmp/kerja
    rm -rf /tmp/kerja/target
    mkdir /tmp/repo
    if [ -d /repo-in ]; then cp -r /repo-in/. /tmp/repo/; fi
    # Mirror Google untuk Maven Central (KEPUTUSAN-861, amandemen ADR-035, SRC-1661 sampai SRC-1663): ID mirror wajib
    # "central" karena daftar checksum terikat ID repositori (checksums-central.sha512), bukan URL. Maven hanya
    # memakai satu mirror per repositori, jadi tidak ada cadangan otomatis ke Central. Daftar SHA-512 tetap mengikat.
    # Mirror kedua blocked=true (KEPUTUSAN-865, SRC-1666/SRC-1667) menolak setiap repositori eksternal selain central
    # sebelum dihubungi; -gs menggantikan settings global image beserta pemblokir HTTP bawaannya.
    printf "%s" "<settings><mirrors><mirror><id>central</id><mirrorOf>central</mirrorOf><url>https://maven-central.storage-download.googleapis.com/maven2/</url></mirror><mirror><id>blocked-external</id><mirrorOf>external:*,!central</mirrorOf><url>http://0.0.0.0/</url><blocked>true</blocked></mirror></mirrors></settings>" >/tmp/settings.xml
    if [ "$FROM_ROOT" = 1 ]; then cd /; else cd /tmp/kerja; fi
    # Ulangan HTTP 429/503 (KEPUTUSAN-826, TD-194; tetap berlaku untuk mirror): bawaan Resolver 1.9.27 hanya
    # 3 ulangan berjeda 5, 10, 15 detik (30 detik) dan habis di CI. 6 ulangan berjeda 10, 20, ..., 60 detik
    # (linear, 210 detik per permintaan); Retry-After di atas 60 detik menghentikan ulangan. Hanya transport, tidak menyentuh kunci checksum.
    mvn --batch-mode --no-transfer-progress --strict-checksums $OFFLINE -s /tmp/settings.xml -gs /tmp/settings.xml \
      -Daether.connector.http.retryHandler.count=6 -Daether.connector.http.retryHandler.interval=10000 \
      -Daether.connector.http.retryHandler.intervalMax=60000 \
      -Daether.connector.http.retryHandler.serviceUnavailable=429,503 \
      -f /tmp/kerja/pom.xml -Dmaven.repo.local=/tmp/repo -Duser.home=/tmp \
      -DargLine="-Drs.phoneVectors=/vektor/phone_id.json -Drs.macVectors=/vektor-mac/mac.json" verify
    ls /tmp/kerja/target/surefire-reports/TEST-*.xml >/dev/null
    if [ -d /repo-out ]; then cp -r /tmp/repo/. /repo-out/; fi
  '
echo "keycloak-provider: LULUS"
