#!/usr/bin/env bash
# scripts/ci/perlu-test-verify.sh: putuskan apakah job matrix `test-verify` (test perilaku scripts/verify.sh, sekitar
# 30 kelompok) perlu dijalankan untuk satu run CI. Dipakai job `deteksi-penjaga` di .github/workflows/ci.yml.
# Keputusan user 2026-12-06 [USER] (KEPUTUSAN-1180); rancangan dan allowlist KEPUTUSAN-1181, KEPUTUSAN-1182.
#
# Pemakaian:
#   perlu-test-verify.sh --event <nama> [--before <sha>] [--forced <bool>] [--created <bool>] [--deleted <bool>]
#                        [--diff-gagal] < daftar-berkas
# stdin: daftar berkas berubah dipisah NUL (keluaran `git diff --no-renames --name-only -z`).
# stdout: tepat satu baris, `true` (jalankan matrix) atau `false` (lewati). Alasan satu baris di stderr.
# Kode keluar 0 bila keputusan diambil; 2 bila argumen salah (job deteksi merah, test-verify-hasil merah).
#
# Gagal-aman: `false` HANYA bila semua syarat berikut terpenuhi, selain itu `true`:
#   1. event `push` (schedule, pull_request, workflow_dispatch, dan event lain selalu `true`);
#   2. `--forced false`, `--created false`, `--deleted false` persis (nilai kosong atau lain dianggap tidak diketahui);
#   3. `--before` SHA heksadesimal 40 atau 64 karakter dan bukan nol semua;
#   4. diff berhasil (`--diff-gagal` tidak diberikan) dan daftar berkas tidak kosong;
#   5. SETIAP berkas cocok allowlist "hanya aplikasi" di bawah dan tidak kena pengecualian.
# Allowlist berisi path aplikasi dan penjaga yang tidak diuji fixture test-verify.sh (mis. crates/arch-check adalah
# penjaga, tetapi test-verify.sh tidak punya fixture untuknya; penjaga itu tetap dijalankan job verify di setiap push).
# Daftar penjaga sengaja tidak dipakai, supaya path baru yang belum dikenal otomatis menjalankan matrix. Portabel bash 3.2.

set -euo pipefail

usage() {
  echo "pemakaian: perlu-test-verify.sh --event <nama> [--before <sha>] [--forced <bool>] [--created <bool>] [--deleted <bool>] [--diff-gagal] < daftar-berkas-NUL" >&2
  exit 2
}

EVENT=""
ADA_EVENT=0
SEBELUM=""
DIPAKSA=""
DIBUAT=""
DIHAPUS=""
DIFF_GAGAL=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --event | --before | --forced | --created | --deleted)
      [ "$#" -ge 2 ] || usage
      case "$1" in
        --event) EVENT="$2" ADA_EVENT=1 ;;
        --before) SEBELUM="$2" ;;
        --forced) DIPAKSA="$2" ;;
        --created) DIBUAT="$2" ;;
        --deleted) DIHAPUS="$2" ;;
      esac
      shift 2
      ;;
    --diff-gagal)
      DIFF_GAGAL=1
      shift
      ;;
    *) usage ;;
  esac
done
[ "$ADA_EVENT" -eq 1 ] && [ -n "$EVENT" ] || usage

putus() { # putus <true|false> <alasan>
  echo "perlu-test-verify: $1 ($2)" >&2
  echo "$1"
  exit 0
}

# Allowlist "hanya aplikasi" (KEPUTUSAN-1181). Setiap berkas di sini diperiksa job `verify` (verify.sh lengkap di
# runner bersih) pada setiap push; yang dilewati hanya test perilaku penjaga itu sendiri.
POLA_DOCS='^docs/.+'
POLA_APPS='^apps/[^/]+/(src|tests)/.+'
POLA_CRATES='^crates/[^/]+/(src|tests)/.+'
POLA_WEB_PAKET='^web/packages/[^/]+/src/.+'
POLA_WEB_APP='^web/[^/]+/src/.+'
POLA_OPENAPI='^openapi/.+'
POLA_SQLX='^\.sqlx/.+'

hanya_aplikasi() { # hanya_aplikasi <path>: kode 0 bila path cocok allowlist dan tidak kena pengecualian
  local p="$1"
  # Bentuk path tidak lazim (git tidak pernah menghasilkannya): tidak dipercaya.
  case "$p" in
    "" | /* | ./* | ../* | */./* | */../* | */. | */.. | *//*) return 1 ;;
  esac
  # Pengecualian (KEPUTUSAN-1182): berkas yang diubah atau dijadikan jangkar langsung oleh fixture
  # scripts/test/test-verify.sh. Perubahannya dapat membuat fixture salah sasaran walau verify.sh tetap hijau.
  #   crates/foundation/: fmt, clippy, test (kelompok hook-test), cache-batal (baris `pub use sensitive::Sensitive;`),
  #     cache-tanpa-rujukan menulis ke crates/foundation/src/lib.rs.
  #   web/packages/ui/src/tokens.css: web-kontras, cache-merah, cache-gagal mengganti `--c-text-secondary: #5c6b6f;`.
  case "$p" in
    crates/foundation/* | web/packages/ui/src/tokens.css) return 1 ;;
  esac
  if [[ "$p" =~ $POLA_DOCS ]] || [[ "$p" =~ $POLA_APPS ]] || [[ "$p" =~ $POLA_CRATES ]] ||
    [[ "$p" =~ $POLA_OPENAPI ]] || [[ "$p" =~ $POLA_SQLX ]]; then
    return 0
  fi
  case "$p" in
    web/packages/*) [[ "$p" =~ $POLA_WEB_PAKET ]] && return 0 ;;
    web/*) [[ "$p" =~ $POLA_WEB_APP ]] && return 0 ;;
  esac
  return 1
}

if [ "$EVENT" != "push" ]; then
  putus true "event $EVENT selalu menjalankan matrix"
fi
if [ "$DIPAKSA" != "false" ] || [ "$DIBUAT" != "false" ] || [ "$DIHAPUS" != "false" ]; then
  putus true "push paksa, ref baru, ref dihapus, atau statusnya tidak diketahui (forced='$DIPAKSA' created='$DIBUAT' deleted='$DIHAPUS')"
fi
if ! [[ "$SEBELUM" =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]] || [[ "$SEBELUM" =~ ^0+$ ]]; then
  putus true "commit sebelum push tidak valid atau nol semua"
fi
if [ "$DIFF_GAGAL" -eq 1 ]; then
  putus true "diff gagal atau commit sebelum push tidak dapat dibaca"
fi

jumlah=0
while IFS= read -r -d '' berkas || [ -n "$berkas" ]; do
  jumlah=$((jumlah + 1))
  if ! hanya_aplikasi "$berkas"; then
    putus true "berkas di luar allowlist hanya-aplikasi: $(printf '%q' "$berkas")"
  fi
done

if [ "$jumlah" -eq 0 ]; then
  putus true "daftar berkas berubah kosong"
fi
putus false "$jumlah berkas, semuanya di allowlist hanya-aplikasi"
