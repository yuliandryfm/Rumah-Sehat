#!/usr/bin/env bash
# Uji negatif kunci checksum Maven provider Keycloak (ADR-035, KEPUTUSAN-773). Setiap mutasi wajib membuat
# scripts/keycloak-provider-check.sh gagal, dan gagal karena checksum artefak yang dituju; kegagalan lain (jaringan,
# sintaks) bukan bukti. Kontrol positif lebih dulu: bentuk asli wajib lulus, sehingga kegagalan berasal dari mutasi.
# Mutasi berjalan offline dari salinan baru repositori lokal hasil kontrol positif, dibuang sesudah tiap kasus
# (artefak yang ditolak tertinggal di repositori lokal, ADR-035 Batasan).
set -euo pipefail
# Variabel pengatur skrip cek dari shell pemanggil tidak boleh ikut (temuan F4 review rantai pasok ADR-035).
unset RS_KCP_REPO_IN RS_KCP_REPO_OUT RS_KCP_ONLINE RS_KCP_FROM_ROOT ONLINE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CEK="$ROOT/scripts/keycloak-provider-check.sh"
MODUL="$ROOT/infra/keycloak/providers/rs-wa-otp"
DAFTAR=.mvn/checksums/checksums-central.sha512
KERJA="$(mktemp -d)"
trap 'rm -rf "$KERJA"' EXIT
gagal=0

# Setiap kasus memakai direktori baru (M, REPO); tidak ada salinan yang ditimpa. Seluruh $KERJA dibuang saat keluar.
n=0
salin() {
  n=$((n + 1))
  mkdir "$KERJA/k$n"
  M="$KERJA/k$n/m"
  REPO="$KERJA/k$n/repo"
  mkdir "$M" "$REPO"
  cp -r "$MODUL/." "$M/"
  cp -r "$KERJA/benih/." "$REPO/"
}

# Ulangan HTTP 429/503 Maven Central (KEPUTUSAN-826, TD-194): perintah mvn skrip cek wajib memuat keempat opsi
# ini persis, masing-masing sekali. Tanpanya kontrol positif online gagal di CI karena batas laju Central.
ULANG=(
  -Daether.connector.http.retryHandler.count=6
  -Daether.connector.http.retryHandler.interval=10000
  -Daether.connector.http.retryHandler.intervalMax=60000
  -Daether.connector.http.retryHandler.serviceUnavailable=429,503
)
cek_ulang() { # cek_ulang <skrip>: perintah mvn pertama (baris lanjutan digabung) memuat setiap opsi ULANG sekali
  local perintah opsi
  perintah="$(awk '/^ *mvn /{a=1} a{s = s " " $0; if ($0 !~ /\\$/) exit} END{print s}' "$1")"
  [ "$(grep -o 'aether\.connector\.http\.retryHandler\.' <<<"$perintah" | wc -l)" = "${#ULANG[@]}" ] || return 1
  for opsi in "${ULANG[@]}"; do
    case " $perintah " in *" $opsi "*) ;; *) return 1 ;; esac
  done
}
if cek_ulang "$CEK"; then
  echo "OK lulus: opsi ulangan 429 ada di perintah mvn"
else
  echo "GAGAL: opsi ulangan 429 tidak lengkap di perintah mvn $CEK"
  exit 1
fi
# Mutasi teks: setiap opsi dibuang, nilai diubah, atau ditimpa opsi kedua wajib ditolak cek_ulang.
asli="$(cat "$CEK")"
i=0
for opsi in "${ULANG[@]}"; do
  for mutasi in buang nilai timpa; do
    i=$((i + 1))
    case "$mutasi" in
      buang) baru="${asli//" $opsi"/}" ;;
      nilai) baru="${asli//" $opsi"/" ${opsi%=*}=1"}" ;;
      timpa) baru="${asli//" $opsi"/" $opsi ${opsi%=*}=0"}" ;;
    esac
    printf '%s\n' "$baru" >"$KERJA/cek-$i.sh"
    if [ "$baru" = "$asli" ]; then
      echo "GAGAL: mutasi $mutasi ${opsi%=*} tidak terpasang"
      gagal=1
    elif cek_ulang "$KERJA/cek-$i.sh"; then
      echo "GAGAL: mutasi $mutasi ${opsi%=*} lolos"
      gagal=1
    fi
  done
done
[ "$gagal" = 0 ] && echo "OK merah: $i mutasi opsi ulangan 429"

# Mirror Google Maven Central ber-ID central (KEPUTUSAN-861, amandemen ADR-035): skrip cek wajib menulis settings.xml
# tepat sekali dengan isi persis ini. ID lain memutus ikatan ke checksums-central.sha512 (originAware). Mirror kedua
# blocked=true menolak repositori eksternal selain central (KEPUTUSAN-865).
SETELAN='<settings><mirrors><mirror><id>central</id><mirrorOf>central</mirrorOf><url>https://maven-central.storage-download.googleapis.com/maven2/</url></mirror><mirror><id>blocked-external</id><mirrorOf>external:*,!central</mirrorOf><url>http://0.0.0.0/</url><blocked>true</blocked></mirror></mirrors></settings>'
cek_setelan() { # cek_setelan <skrip>: satu-satunya penulisan /tmp/settings.xml berisi SETELAN persis
  local tulis
  tulis="$(grep -F '>/tmp/settings.xml' "$1")" || return 1
  [ "$(wc -l <<<"$tulis")" = 1 ] || return 1
  [ "$tulis" = "    printf \"%s\" \"$SETELAN\" >/tmp/settings.xml" ]
}
if cek_setelan "$CEK"; then
  echo "OK lulus: settings.xml memuat mirror central"
else
  echo "GAGAL: settings.xml di $CEK bukan mirror central acuan"
  exit 1
fi
j=0
for mutasi in 's#<id>central</id>#<id>google-maven-central</id>#' 's#<mirrorOf>central</mirrorOf>#<mirrorOf>*</mirrorOf>#' \
  's#https://maven-central\.storage#http://maven-central.storage#' 's#<settings><mirrors>.*</mirrors></settings>#<settings/>#' \
  's#<mirror><id>blocked-external</id>.*</mirror></mirrors>#</mirrors>#' 's#<blocked>true</blocked>#<blocked>false</blocked>#' \
  's#external:\*,!central#external:http:*#'; do
  j=$((j + 1))
  sed "/>\/tmp\/settings\.xml/$mutasi" "$CEK" >"$KERJA/setelan-$j.sh"
  if cmp -s "$CEK" "$KERJA/setelan-$j.sh"; then
    echo "GAGAL: mutasi settings $mutasi tidak terpasang"
    gagal=1
  elif cek_setelan "$KERJA/setelan-$j.sh"; then
    echo "GAGAL: mutasi settings $mutasi lolos"
    gagal=1
  fi
done
[ "$gagal" = 0 ] && echo "OK merah: $j mutasi settings mirror"

# Kontrol positif: online dari repositori kosong; hasilnya menjadi benih kasus offline.
mkdir "$KERJA/benih"
if ! RS_KCP_REPO_OUT="$KERJA/benih" bash "$CEK" "$MODUL" >"$KERJA/log" 2>&1; then
  tail -n 30 "$KERJA/log"
  echo "GAGAL: bentuk asli tidak lulus"
  exit 1
fi
echo "OK lulus: bentuk asli (online, repositori kosong)"

# Kontrol positif offline dan dari direktori kerja lain: benih cukup dan basedir daftar tidak bergantung cwd.
salin
if ! RS_KCP_REPO_IN="$REPO" RS_KCP_FROM_ROOT=1 bash "$CEK" "$M" >"$KERJA/log" 2>&1; then
  tail -n 30 "$KERJA/log"
  echo "GAGAL: bentuk asli offline dari / tidak lulus"
  exit 1
fi
echo "OK lulus: bentuk asli (offline, mvn dari /)"

# harus_merah nama pola...: skrip cek wajib gagal, dan setiap pola (ERE) wajib cocok utuh di satu baris log.
# ONLINE=1 di lingkungan = tetap online.
harus_merah() {
  local nama="$1" pola
  shift
  if RS_KCP_REPO_IN="$REPO" RS_KCP_ONLINE="${ONLINE:-}" bash "$CEK" "$M" >"$KERJA/log" 2>&1; then
    echo "GAGAL: $nama lolos"
    gagal=1
    return
  fi
  for pola in "$@"; do
    if ! grep -Eq -- "$pola" "$KERJA/log"; then
      echo "GAGAL: $nama merah karena sebab lain (tidak ada baris: $pola)"
      tail -n 30 "$KERJA/log"
      gagal=1
      return
    fi
  done
  echo "OK merah: $nama"
}

# ubah_hash path: digit heksadesimal pertama baris path di daftar salinan $M diganti digit lain (selalu berubah).
ubah_hash() {
  awk -v p="  $1" 'index($0, p) == 129 { c = substr($0, 1, 1); $0 = (c == "0" ? "1" : "0") substr($0, 2) } { print }' \
    "$M/$DAFTAR" >"$M/$DAFTAR.baru"
  mv "$M/$DAFTAR.baru" "$M/$DAFTAR"
  if grep -qF -f <(grep -F "  $1" "$MODUL/$DAFTAR") "$M/$DAFTAR"; then
    echo "GAGAL: mutasi hash $1 tidak terpasang"
    gagal=1
  fi
}

# Hash diubah dan baris dihapus, untuk JAR dan POM dependensi, POM induk, BOM yang diimpor, JAR dan POM plugin, JAR
# dependensi plugin, dan provider surefire yang baru diselesaikan saat test berjalan. Pesan Resolver 1.9.27 dan
# koordinat artefak yang dituju wajib berada di baris yang sama (temuan F1 dan F3 review rantai pasok ADR-035).
for kasus in \
  'org/keycloak/keycloak-core/26.8.2/keycloak-core-26.8.2.jar|org.keycloak:keycloak-core:jar:26.8.2' \
  'org/keycloak/keycloak-core/26.8.2/keycloak-core-26.8.2.pom|org.keycloak:keycloak-core:pom:26.8.2' \
  'jakarta/ws/rs/jakarta.ws.rs-api/3.1.0/jakarta.ws.rs-api-3.1.0.jar|jakarta.ws.rs:jakarta.ws.rs-api:jar:3.1.0' \
  'org/keycloak/keycloak-parent/26.8.2/keycloak-parent-26.8.2.pom|org.keycloak:keycloak-parent:pom:26.8.2' \
  'com/fasterxml/jackson/jackson-bom/2.21.7/jackson-bom-2.21.7.pom|com.fasterxml.jackson:jackson-bom:pom:2.21.7' \
  'org/apache/maven/plugins/maven-compiler-plugin/3.16.0/maven-compiler-plugin-3.16.0.jar|org.apache.maven.plugins:maven-compiler-plugin:jar:3.16.0' \
  'org/apache/maven/plugins/maven-compiler-plugin/3.16.0/maven-compiler-plugin-3.16.0.pom|org.apache.maven.plugins:maven-compiler-plugin:pom:3.16.0' \
  'org/codehaus/plexus/plexus-compiler-api/2.17.0/plexus-compiler-api-2.17.0.jar|org.codehaus.plexus:plexus-compiler-api:jar:2.17.0' \
  'org/apache/maven/surefire/surefire-junit-platform/3.6.1/surefire-junit-platform-3.6.1.jar|org.apache.maven.surefire:surefire-junit-platform:jar:3.6.1'; do
  path="${kasus%%|*}"
  koordinat="${kasus#*|}"
  k="${koordinat//./\\.}"
  salin
  if ! grep -qF "  $path" "$M/$DAFTAR"; then
    echo "GAGAL: $path tidak ada di daftar"
    gagal=1
    continue
  fi
  ubah_hash "$path"
  harus_merah "hash diubah: $path" "Artifact $k trusted checksum mismatch: summaryFile="
  salin
  grep -vF "  $path" "$M/$DAFTAR" >"$M/$DAFTAR.baru"
  mv "$M/$DAFTAR.baru" "$M/$DAFTAR"
  harus_merah "baris dihapus: $path" "Missing from summaryFile trusted checksum\(s\) \[SHA-512\] for artifact $k( |$)"
done

# Artefak yang diunduh ulang lewat mirror (online, dibuang dari benih) dengan hash daftar diubah: tetap ditolak.
salin
rm -rf "$REPO/org/keycloak/keycloak-core/26.8.2"
ubah_hash org/keycloak/keycloak-core/26.8.2/keycloak-core-26.8.2.jar
ONLINE=1 harus_merah "hash diubah, diunduh lewat mirror: keycloak-core JAR" \
  "Artifact org\.keycloak:keycloak-core:jar:26\.8\.2 trusted checksum mismatch: summaryFile="

# Daftar dihapus: tidak ditolak skrip, wajib ditolak Maven (peta kosong + failIfMissing).
salin
rm "$M/$DAFTAR"
harus_merah "daftar dihapus" "Missing from summaryFile trusted checksum\(s\) \[SHA-512\] for artifact [^ ]+:[^ ]+:[^ ]+:[^ ]+"

# POM proyek diubah ke versi lain yang tidak ada di daftar (online: artefak baru diunduh lalu ditolak daftar).
salin
sed -i 's#<junit.version>6.1.3<#<junit.version>6.1.2<#' "$M/pom.xml"
grep -q '<junit.version>6.1.2<' "$M/pom.xml" || { echo "GAGAL: mutasi POM tidak terpasang"; gagal=1; }
ONLINE=1 harus_merah "POM proyek diubah" "Missing from summaryFile trusted checksum\(s\) \[SHA-512\] for artifact org\.junit[.a-z]*:[a-z-]+:(pom|jar):6\.1\.2( |$)"

# Bentuk daftar yang hanya diperingatkan Resolver: ditolak skrip.
salin
head -n 1 "$M/$DAFTAR" >"$KERJA/baris"
cat "$KERJA/baris" >>"$M/$DAFTAR"
harus_merah "path ganda" "^path ganda$" "^GAGAL: daftar checksum tidak valid$"
salin
echo "bukan-hash  a/b.jar" >>"$M/$DAFTAR"
harus_merah "baris salah bentuk" "^baris tidak valid$" "^GAGAL: daftar checksum tidak valid$"

# Kunci tidak dapat dimatikan lewat maven.config.
salin
sed -i 's/failIfMissing=true/failIfMissing=false/' "$M/.mvn/maven.config"
harus_merah "maven.config diubah" "^GAGAL: maven.config berbeda dari acuan$"
salin
printf '%s\n' '<extensions/>' >"$M/.mvn/extensions.xml"
harus_merah "berkas .mvn tambahan" "^GAGAL: isi .mvn di luar acuan$"

[ "$gagal" = 0 ] && echo "test-keycloak-provider: LULUS"
exit "$gagal"
