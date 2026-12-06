#!/usr/bin/env bash
# scripts/test/test-perlu-test-verify.sh: test unit keputusan job CI `deteksi-penjaga` dan job agregat
# `test-verify-hasil` (KEPUTUSAN-1180 sampai KEPUTUSAN-1182).
#
# Menguji:
#   - scripts/ci/perlu-test-verify.sh: dari jenis event, data push, dan daftar berkas berubah (stdin, dipisah NUL),
#     mencetak `true` (matrix test-verify jalan) atau `false` (dilewati). Gagal-aman: `false` hanya bila event push
#     biasa, diff berhasil, daftar tidak kosong, dan SETIAP berkas cocok allowlist "hanya aplikasi".
#   - penilaian job test-verify-hasil, diambil apa adanya dari .github/workflows/ci.yml (penanda >>> dan <<<):
#     lulus hanya bila (deteksi success dan jalan=false dan matrix skipped) atau (deteksi success dan jalan=true
#     dan matrix success); juga struktur needs/if job deteksi-penjaga, test-verify, dan test-verify-hasil.
# Cepat (detik), tanpa Docker dan tanpa jaringan; dijalankan CI di job verify dan boleh dijalankan lokal.
# Portabel bash 3.2. Tidak menerima argumen.

set -euo pipefail

if [ "$#" -ne 0 ]; then
  echo "test-perlu-test-verify.sh: tidak menerima argumen." >&2
  exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PERLU="$ROOT/scripts/ci/perlu-test-verify.sh"
CI="$ROOT/.github/workflows/ci.yml"
KERJA="$(mktemp -d "${TMPDIR:-/tmp}/test-perlu-test-verify.XXXXXX")"
trap 'rm -rf "$KERJA"' EXIT

LULUS=0
GAGAL=0
SHA_A="0123456789abcdef0123456789abcdef01234567"
NOL="0000000000000000000000000000000000000000"

catat() { # catat <nama> <aktual> <diharapkan>
  if [ "$2" = "$3" ]; then
    LULUS=$((LULUS + 1))
    echo "LULUS  $1"
  else
    GAGAL=$((GAGAL + 1))
    echo "GAGAL  $1 (hasil '$2', diharapkan '$3')" >&2
  fi
}

# putuskan <argumen ...> -- <berkas ...>: jalankan perlu-test-verify.sh dengan berkas dipisah NUL di stdin.
# Cetak keluaran stdout skrip, atau "kode=<n>" bila skrip keluar bukan 0.
putuskan() {
  local args=() keluar kode=0
  while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
    args+=("$1")
    shift
  done
  [ "$#" -gt 0 ] && shift
  : >"$KERJA/stdin"
  local f
  for f in "$@"; do
    printf '%s\0' "$f" >>"$KERJA/stdin"
  done
  keluar="$(bash "$PERLU" ${args[@]+"${args[@]}"} <"$KERJA/stdin" 2>"$KERJA/stderr")" || kode=$?
  if [ "$kode" -ne 0 ]; then
    printf 'kode=%s' "$kode"
  else
    printf '%s' "$keluar"
  fi
}

PUSH=(--event push --before "$SHA_A" --forced false --created false --deleted false)

# --- Push biasa: hanya berkas aplikasi -> false ---
catat "docs-saja-false" "$(putuskan "${PUSH[@]}" -- docs/backlog.md docs/adr/ADR-021-keamanan-klien-akses-admin-pipeline.md)" false
catat "apps-src-false" "$(putuskan "${PUSH[@]}" -- apps/rs-backend/src/main.rs apps/rs-backend/src/modules/profile/mod.rs)" false
catat "apps-tests-false" "$(putuskan "${PUSH[@]}" -- apps/rs-backend/tests/profile_identity_api.rs)" false
catat "crates-src-tests-false" "$(putuskan "${PUSH[@]}" -- crates/status-flow/src/lib.rs crates/authz/tests/x.rs)" false
catat "web-src-false" "$(putuskan "${PUSH[@]}" -- web/backoffice/src/app/page.tsx web/korporat/src/lib/hr/klien.ts)" false
catat "web-packages-src-false" "$(putuskan "${PUSH[@]}" -- web/packages/bff-auth/src/http.ts web/packages/ui/src/Tombol.tsx)" false
catat "openapi-sqlx-false" "$(putuskan "${PUSH[@]}" -- openapi/korporat.json .sqlx/query-abc.json)" false
catat "campuran-aplikasi-saja-false" "$(putuskan "${PUSH[@]}" -- docs/x.md apps/rs-backend/src/a.rs web/situs/src/b.ts openapi/ops.json)" false
catat "path-dengan-spasi-aplikasi-false" "$(putuskan "${PUSH[@]}" -- "docs/design/aset/logo ruang sehat.svg" "web/situs/src/komponen/a b.tsx")" false
catat "path-dengan-baris-baru-di-docs-false" "$(putuskan "${PUSH[@]}" -- "docs/a"$'\n'"b.md")" false

# --- Push biasa: ada berkas penjaga atau berkas di luar allowlist -> true ---
catat "cargo-lock-true" "$(putuskan "${PUSH[@]}" -- Cargo.lock)" true
catat "cargo-toml-crate-true" "$(putuskan "${PUSH[@]}" -- crates/status-flow/Cargo.toml)" true
catat "pnpm-lock-true" "$(putuskan "${PUSH[@]}" -- web/pnpm-lock.yaml)" true
catat "package-json-true" "$(putuskan "${PUSH[@]}" -- web/korporat/package.json)" true
catat "scripts-true" "$(putuskan "${PUSH[@]}" -- scripts/db-migrations-check.sh)" true
catat "github-true" "$(putuskan "${PUSH[@]}" -- .github/workflows/ci.yml)" true
catat "githooks-true" "$(putuskan "${PUSH[@]}" -- .githooks/pre-commit)" true
catat "infra-true" "$(putuskan "${PUSH[@]}" -- infra/local/compose.yaml)" true
catat "db-true" "$(putuskan "${PUSH[@]}" -- db/migrations/app/20261201000000_x.sql)" true
catat "konfigurasi-alat-true" "$(putuskan "${PUSH[@]}" -- deny.toml)" true
catat "gitleaks-true" "$(putuskan "${PUSH[@]}" -- .gitleaks.toml)" true
catat "osv-true" "$(putuskan "${PUSH[@]}" -- osv-scanner.toml)" true
catat "rust-toolchain-true" "$(putuskan "${PUSH[@]}" -- rust-toolchain.toml)" true
catat "berkas-akar-lain-true" "$(putuskan "${PUSH[@]}" -- CLAUDE.md)" true
catat "web-config-true" "$(putuskan "${PUSH[@]}" -- web/eslint.config.js)" true
catat "web-scripts-paket-true" "$(putuskan "${PUSH[@]}" -- web/packages/ui/scripts/kontras.mjs)" true
catat "apps-build-rs-true" "$(putuskan "${PUSH[@]}" -- apps/rs-backend/build.rs)" true
catat "campuran-dengan-scripts-true" "$(putuskan "${PUSH[@]}" -- docs/x.md apps/rs-backend/src/a.rs scripts/verify-penuh.sh)" true
catat "campuran-dengan-lockfile-true" "$(putuskan "${PUSH[@]}" -- web/situs/src/a.ts Cargo.lock docs/y.md)" true
catat "path-dengan-spasi-penjaga-true" "$(putuskan "${PUSH[@]}" -- "docs/a b.md" "scripts/ci/alat baru.sh")" true

# --- Berkas yang dipakai fixture test-verify.sh secara langsung (pengecualian allowlist) -> true ---
catat "crates-foundation-src-true" "$(putuskan "${PUSH[@]}" -- crates/foundation/src/lib.rs)" true
catat "crates-foundation-tests-true" "$(putuskan "${PUSH[@]}" -- crates/foundation/tests/a.rs)" true
catat "tokens-css-true" "$(putuskan "${PUSH[@]}" -- web/packages/ui/src/tokens.css)" true

# --- Bentuk path yang mencurigakan atau tidak lazim -> true ---
catat "path-dot-dot-true" "$(putuskan "${PUSH[@]}" -- "docs/../scripts/verify.sh")" true
catat "path-dot-true" "$(putuskan "${PUSH[@]}" -- "docs/./a.md")" true
catat "path-absolut-true" "$(putuskan "${PUSH[@]}" -- "/docs/a.md")" true
catat "path-garis-miring-ganda-true" "$(putuskan "${PUSH[@]}" -- "docs//a.md")" true
catat "docs-direktori-saja-true" "$(putuskan "${PUSH[@]}" -- "docs")" true
catat "apps-src-langsung-di-apps-true" "$(putuskan "${PUSH[@]}" -- "apps/src/a.rs")" true
catat "web-packages-src-tanpa-paket-true" "$(putuskan "${PUSH[@]}" -- "web/packages/src/a.ts")" true
catat "crates-src-bersarang-true" "$(putuskan "${PUSH[@]}" -- "crates/a/b/src/c.rs")" true

# --- Daftar kosong atau diff gagal -> true ---
catat "daftar-kosong-true" "$(putuskan "${PUSH[@]}" --)" true
catat "diff-gagal-true" "$(putuskan "${PUSH[@]}" --diff-gagal -- docs/a.md)" true

# --- Event selain push biasa -> true, walau berkas hanya docs ---
catat "schedule-true" "$(putuskan --event schedule -- docs/a.md)" true
catat "pull-request-true" "$(putuskan --event pull_request --before "$SHA_A" --forced false --created false --deleted false -- docs/a.md)" true
catat "workflow-dispatch-true" "$(putuskan --event workflow_dispatch -- docs/a.md)" true
catat "event-tak-dikenal-true" "$(putuskan --event merge_group -- docs/a.md)" true
catat "before-nol-true" "$(putuskan --event push --before "$NOL" --forced false --created false --deleted false -- docs/a.md)" true
catat "before-kosong-true" "$(putuskan --event push --before "" --forced false --created false --deleted false -- docs/a.md)" true
catat "before-tanpa-opsi-true" "$(putuskan --event push --forced false --created false --deleted false -- docs/a.md)" true
catat "before-bukan-sha-true" "$(putuskan --event push --before "HEAD~1" --forced false --created false --deleted false -- docs/a.md)" true
catat "forced-true" "$(putuskan --event push --before "$SHA_A" --forced true --created false --deleted false -- docs/a.md)" true
catat "created-true" "$(putuskan --event push --before "$SHA_A" --forced false --created true --deleted false -- docs/a.md)" true
catat "deleted-true" "$(putuskan --event push --before "$SHA_A" --forced false --created false --deleted true -- docs/a.md)" true
catat "forced-kosong-true" "$(putuskan --event push --before "$SHA_A" --forced "" --created false --deleted false -- docs/a.md)" true
catat "created-tak-diketahui-true" "$(putuskan --event push --before "$SHA_A" --forced false --deleted false -- docs/a.md)" true

# --- Argumen salah -> kode 2 (job deteksi merah, test-verify-hasil merah) ---
catat "tanpa-event-kode-2" "$(putuskan -- docs/a.md)" kode=2
catat "opsi-asing-kode-2" "$(putuskan --event push --bukan-opsi -- docs/a.md)" kode=2
catat "opsi-tanpa-nilai-kode-2" "$(putuskan --event)" kode=2

# --- Keluaran tepat satu baris true/false, alasan di stderr ---
putuskan "${PUSH[@]}" -- docs/a.md >/dev/null
catat "alasan-di-stderr" "$(grep -c . "$KERJA/stderr" | tr -d ' ')" 1
catat "keluaran-satu-baris" "$(bash "$PERLU" "${PUSH[@]}" < <(printf 'docs/a.md\0') 2>/dev/null | wc -l | tr -d ' ')" 1

# --- Penilaian test-verify-hasil ---
# Logika diambil apa adanya dari job test-verify-hasil di ci.yml (baris di antara penanda >>> dan <<<, indentasi
# dibuang), lalu dijalankan dengan env yang sama dengan job itu. Penanda hilang = test MERAH.
awk '/# >>> penilaian test-verify-hasil$/ { p = 1; next } /# <<< penilaian test-verify-hasil$/ { p = 0 } p' "$CI" |
  sed 's/^          //' >"$KERJA/nilai.sh"
if grep -q 'merah "job deteksi-penjaga tidak success"' "$KERJA/nilai.sh"; then
  catat "penilaian-diambil-dari-ci-yml" 0 0
else
  catat "penilaian-diambil-dari-ci-yml" 1 0
fi
nilai_hasil() { # nilai_hasil <deteksi> <jalan> <matrix>: cetak kode keluar penilaian
  local kode=0
  HASIL_DETEKSI="$1" JALAN="$2" HASIL_MATRIX="$3" bash -eo pipefail "$KERJA/nilai.sh" >/dev/null 2>&1 || kode=$?
  printf '%s' "$kode"
}
catat "hasil-jalan-true-matrix-success-lulus" "$(nilai_hasil success true success)" 0
catat "hasil-jalan-false-matrix-skipped-lulus" "$(nilai_hasil success false skipped)" 0
catat "hasil-jalan-true-matrix-failure-merah" "$(nilai_hasil success true failure)" 1
catat "hasil-jalan-true-matrix-cancelled-merah" "$(nilai_hasil success true cancelled)" 1
catat "hasil-jalan-true-matrix-skipped-merah" "$(nilai_hasil success true skipped)" 1
catat "hasil-jalan-false-matrix-success-merah" "$(nilai_hasil success false success)" 1
catat "hasil-jalan-false-matrix-failure-merah" "$(nilai_hasil success false failure)" 1
catat "hasil-deteksi-failure-merah" "$(nilai_hasil failure '' skipped)" 1
catat "hasil-deteksi-cancelled-merah" "$(nilai_hasil cancelled '' skipped)" 1
catat "hasil-deteksi-skipped-merah" "$(nilai_hasil skipped '' skipped)" 1
catat "hasil-deteksi-failure-jalan-false-merah" "$(nilai_hasil failure false skipped)" 1
catat "hasil-deteksi-kosong-merah" "$(nilai_hasil '' '' '')" 1
catat "hasil-jalan-kosong-merah" "$(nilai_hasil success '' skipped)" 1
catat "hasil-jalan-tak-dikenal-merah" "$(nilai_hasil success TRUE success)" 1

# --- Struktur ci.yml yang menjadi dasar penilaian di atas ---
# test-verify bergantung pada deteksi-penjaga dan memakai keluaran jalan; test-verify-hasil memakai always() dan
# needs ke keduanya. Pemeriksaan teks sederhana (tanpa parser YAML) supaya tidak bergantung pada alat tambahan.
blok_job() { # blok_job <id>: cetak baris job <id> di ci.yml sampai job berikutnya
  awk -v id="  $1:" '$0 == id { p = 1; print; next } p && /^  [a-z][a-z0-9-]*:$/ { exit } p' "$CI"
}
blok_job test-verify >"$KERJA/job-tv.txt"
blok_job test-verify-hasil >"$KERJA/job-tvh.txt"
blok_job deteksi-penjaga >"$KERJA/job-dp.txt"
ada() { grep -Fxq -- "$1" "$2" && echo 0 || echo 1; }
catat "ci-test-verify-needs-deteksi" "$(ada "    needs: [deteksi-penjaga]" "$KERJA/job-tv.txt")" 0
catat "ci-test-verify-if-jalan-true" "$(ada "    if: needs.deteksi-penjaga.outputs.jalan == 'true'" "$KERJA/job-tv.txt")" 0
catat "ci-hasil-needs-keduanya" "$(ada "    needs: [deteksi-penjaga, test-verify]" "$KERJA/job-tvh.txt")" 0
catat "ci-hasil-if-always" "$(ada "    if: always()" "$KERJA/job-tvh.txt")" 0
catat "ci-deteksi-keluaran-jalan" "$(ada "      jalan: \${{ steps.putuskan.outputs.jalan }}" "$KERJA/job-dp.txt")" 0
catat "ci-deteksi-memanggil-skrip" "$(grep -q 'bash scripts/ci/perlu-test-verify.sh' "$KERJA/job-dp.txt" && echo 0 || echo 1)" 0
catat "ci-deteksi-tanpa-secret" "$(grep -q 'secrets\.' "$KERJA/job-dp.txt" && echo 1 || echo 0)" 0
# Tripwire review keamanan C-1: baris persis yang menentukan masukan keputusan dan penilaian. Mengubahnya (mis. env
# yang diambil dari konteks lain, diff tanpa -z atau dengan deteksi rename, blok penilaian yang tidak diawali penanda)
# membuat test ini MERAH sehingga perubahan itu terlihat dan harus disengaja.
for baris in \
  '          PERISTIWA: ${{ github.event_name }}' \
  '          SEBELUM: ${{ github.event.before }}' \
  '          SESUDAH: ${{ github.sha }}' \
  '          DIPAKSA: ${{ github.event.forced }}' \
  '          DIBUAT: ${{ github.event.created }}' \
  '          DIHAPUS: ${{ github.event.deleted }}' \
  '              git diff --no-renames --name-only -z "$SEBELUM" "$SESUDAH" -- >"$daftar" || opsi+=(--diff-gagal)'; do
  catat "ci-deteksi-baris-persis: ${baris#"${baris%%[! ]*}"}" "$(ada "$baris" "$KERJA/job-dp.txt")" 0
done
for baris in \
  '          HASIL_DETEKSI: ${{ needs.deteksi-penjaga.result }}' \
  '          JALAN: ${{ needs.deteksi-penjaga.outputs.jalan }}' \
  '          HASIL_MATRIX: ${{ needs.test-verify.result }}'; do
  catat "ci-hasil-baris-persis: ${baris#"${baris%%[! ]*}"}" "$(ada "$baris" "$KERJA/job-tvh.txt")" 0
done
catat "ci-hasil-run-diawali-penanda" "$(awk '/^        run: \|$/ { getline; print; exit }' "$KERJA/job-tvh.txt" | grep -Fxq '          # >>> penilaian test-verify-hasil' && echo 0 || echo 1)" 0
catat "ci-hasil-satu-langkah-run" "$(grep -c '^        run:' "$KERJA/job-tvh.txt" | tr -d ' ')" 1
catat "ci-tanpa-pull-request-target" "$(grep -q 'pull_request_target:' "$CI" && echo 1 || echo 0)" 0
catat "ci-permissions-contents-read" "$(ada "  contents: read" "$CI")" 0

echo ""
echo "Lulus: $LULUS, gagal: $GAGAL"
if [ "$GAGAL" -ne 0 ] || [ "$LULUS" -eq 0 ]; then
  echo "HASIL: MERAH"
  exit 1
fi
echo "HASIL: HIJAU"
