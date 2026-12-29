#!/usr/bin/env bash
# scripts/db-migrations-check.sh: langkah 2b scripts/verify.sh (F1-T15). Menerapkan semua migrasi
# db/migrations/<app|audit|rme>/ dengan sqlx-cli ke PostgreSQL 18 kosong sekali pakai, sebagai role
# migrasi dinamis tiruan OpenBao (bukan superuser), lalu test katalog wajib dan test negatif.
#
# Modul kritis T1 (ADR-008, ADR-021 butir 4). Dasar: docs/05-physical-schema.md §3.4, §3.5, §4,
# §11, §12 (T-01–T-09, T-18, T-22–T-24); KEPUTUSAN-82, KEPUTUSAN-140, KEPUTUSAN-158.
#
# Urutan:
#   1. Pemeriksaan teks berkas migrasi (nama, maju saja, penjaga di awal berkas, T-23) + test
#      negatif pemeriksa dengan berkas rusak buatan. Sejak TD-01 (a), SQL dinamis (EXECUTE) hanya
#      boleh berbentuk templat §6.2 persis (allowlist, temuan_execute). Pemeriksaan teks tetap
#      bukan kontrol tunggal: event trigger runtime (TD-01 b, KEPUTUSAN-158) + T-08 + review DBA.
#   1b. Urutan terhadap basis git (merge-base dengan main/tahap-08-fase-1): berkas basis identik,
#      berkas baru berversi lebih besar; penjaga DO berkas lanjutan menolak bila _sqlx_migrations
#      sudah memuat versi lebih besar (templat db/test/templat-penjaga-lanjutan-*.sql).
#      Butir untuk task skrip deploy production (review DBA 3c): skrip deploy wajib menolak
#      menerapkan berkas yang versinya lebih kecil dari versi tertinggi di _sqlx_migrations target
#      dan berkas yang checksum-nya berbeda, sebelum memanggil sqlx.
#   2. Kontainer PostgreSQL (image dipin sama dengan infra/local/compose.yaml dan
#      scripts/db-roles-check.sh), hanya terbuka di 127.0.0.1 port acak; bootstrap db/roles/*.sql.
#   3. Test negatif penjaga SEBELUM migrasi: setiap berkas dijalankan role salah (superuser, role
#      aplikasi, role dinamis tanpa "SET role") dan pada urutan/target salah (bootstrap belum
#      lengkap, database salah, pemilik sistem lain) wajib ditolak tanpa mengubah katalog.
#   4. sqlx migrate run per database dengan role dinamis tiruan (§3.4 creation_statements oleh
#      openbao_*_admin, password acak sekali pakai lewat TCP lokal); dijalankan DUA KALI
#      (idempoten: putaran kedua tanpa migrasi baru dan katalog identik); berkas yang diubah
#      setelah diterapkan wajib ditolak checksum sqlx.
#   4b. (F1-T21) Berkas audit lanjutan dijalankan ulang setelah migrasi dengan role salah: penjaga
#      (util.fn_audit_role) menolak sebelum pernyataan lain; katalog tidak berubah.
#   5. Test katalog db/test/*.sql per database (baris "-- blok-migrasi:" meneruskan blok pengisian
#      berkas migrasi sebagai variabel psql, TD-2806); role/keanggotaan tidak berubah oleh migrasi;
#      revocation_statements (DROP ROLE) berhasil = role dinamis tidak memiliki objek (T-04).
# Kontainer dan direktori kerja selalu dihapus (trap). Portabel bash 3.2, tanpa `head`.
# Pakai: bash scripts/db-migrations-check.sh [rinci]

set -euo pipefail

if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != "rinci" ]; }; then
  echo "pakai: bash scripts/db-migrations-check.sh [rinci]" >&2
  exit 2
fi
RINCI="${1:-}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# sqlx-cli dipin (docs/05-stack.md §1.1, SRC-182, SRC-399). Dicari dulu di lokasi khusus versi
# (tidak bentrok dengan sqlx-cli versi lain di ~/.cargo/bin milik proyek lain di mesin yang sama),
# lalu di PATH; versinya selalu diperiksa.
SQLX_VERSI="0.9.1"
SQLX_ROOT="$HOME/.local/share/ruang-sehat/sqlx-cli-$SQLX_VERSI"

LULUS=0
GAGAL=0
CONTAINER=""
KERJA="$(mktemp -d)"

bersihkan() {
  if [ -n "$CONTAINER" ]; then
    docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
  fi
  rm -rf "$KERJA"
}
trap bersihkan EXIT

tandai() { # tandai <lulus|gagal> <pesan>
  if [ "$1" = "lulus" ]; then
    LULUS=$((LULUS + 1))
    [ -n "$RINCI" ] && echo "  LULUS $2"
  else
    GAGAL=$((GAGAL + 1))
    echo "  GAGAL $2" >&2
  fi
  return 0
}

# cocok <teks> <opsi/pola grep...>: grep atas isi variabel lewat here-string. Pengganti
# `printf ... | grep -q`: dengan pipefail, grep -q yang keluar lebih awal membuat printf terkena
# SIGPIPE sehingga pipeline gagal walaupun pola cocok (flake, review keamanan TD-01).
cocok() {
  local teks="$1"
  shift
  grep "$@" <<<"$teks"
}

for alat in docker awk od; do
  if ! command -v "$alat" >/dev/null 2>&1; then
    echo "$alat tidak ditemukan di PATH" >&2
    exit 1
  fi
done
SQLX="$SQLX_ROOT/bin/sqlx"
if [ ! -x "$SQLX" ]; then
  SQLX="$(command -v sqlx || true)"
fi
VERSI_AKTIF=""
[ -n "$SQLX" ] && VERSI_AKTIF="$("$SQLX" --version | sed -n '1p' | sed 's/^sqlx-cli //')"
if [ "$VERSI_AKTIF" != "$SQLX_VERSI" ]; then
  echo "sqlx-cli $SQLX_VERSI tidak ditemukan (di $SQLX_ROOT/bin maupun PATH: ${VERSI_AKTIF:-tidak ada}); docs/05-stack.md §1.1" >&2
  echo "  pasang: cargo install sqlx-cli --version $SQLX_VERSI --locked --no-default-features --features postgres,rustls --root $SQLX_ROOT" >&2
  exit 1
fi
# Test per tabel database ruang_sehat (struktur khusus + perilaku role sungguhan), satu berkas per
# task migrasi (F1-T16 dst.). Daftar eksplisit: berkas yang hilang GAGAL, tidak dilewati diam-diam.
TEST_TABEL_APP="db/test/tabel-app-a1.sql db/test/tabel-app-a19.sql db/test/tabel-app-a2.sql db/test/tabel-app-a3.sql db/test/tabel-app-a4.sql db/test/tabel-app-a15.sql db/test/tabel-app-a16.sql db/test/tabel-app-a17.sql db/test/tabel-app-a17-salinan.sql db/test/tabel-app-a20.sql db/test/tabel-app-a22.sql db/test/tabel-app-a20-kehadiran.sql db/test/tabel-app-a22-penyelesaian.sql db/test/tabel-app-a20-ringkasan.sql db/test/tabel-app-a5.sql db/test/tabel-app-a6.sql db/test/tabel-app-a13.sql db/test/tabel-app-a32.sql db/test/tabel-app-a18.sql db/test/tabel-app-a18-keluar.sql db/test/tabel-app-a18-kesehatan.sql db/test/tabel-app-a8.sql db/test/tabel-app-a22-rekonsiliasi.sql db/test/tabel-app-a20-persetujuan-berbagi.sql db/test/tabel-app-a10-hasil-lab.sql db/test/tabel-app-a9-konsultasi.sql db/test/tabel-app-a9-konsultasi-2.sql db/test/tabel-app-a14-refund.sql db/test/tabel-app-a8-pengisian-pb01.sql db/test/tabel-app-a14-klaim.sql"
# Test per tabel database audit (F1-T21 dst.), dijalankan ke ruang_sehat_audit dan rme_audit.
TEST_TABEL_AUDIT="db/test/tabel-audit-b.sql"
for f in db/test/lib.sql db/test/katalog.sql db/test/util-app.sql db/test/kelas-app.sql \
  db/test/util-audit.sql db/test/kelas-audit.sql db/roles/app.sql db/roles/audit.sql db/roles/rme.sql \
  $TEST_TABEL_APP $TEST_TABEL_AUDIT; do
  if [ ! -f "$f" ]; then
    echo "berkas tidak ada: $f" >&2
    exit 1
  fi
done

acak() { od -An -N16 -tx1 /dev/urandom | tr -d ' \n'; }

# ---------------------------------------------------------------------------------------------
# 1. Pemeriksaan teks berkas migrasi
# ---------------------------------------------------------------------------------------------
# tanpa_komentar: buang komentar SQL -- (sampai akhir baris) dan /* */ (bersarang) dari stdin.
# Literal '...' (dengan '' sebagai kutip di dalamnya) dilewati utuh; isi dollar-quote diperlakukan
# sebagai kode (badan DO/fungsi), sehingga komentar di dalamnya ikut dibuang. Karena penyederhanaan
# ini, pola juga dicari di teks mentah (gabungan keduanya).
tanpa_komentar() {
  awk '{ s = s $0 "\n" }
    END {
      n = length(s); d = 0; q = 0; i = 1; out = ""
      while (i <= n) {
        ch = substr(s, i, 1); c = substr(s, i, 2)
        if (q) { out = out ch; i++; if (ch == "\047") q = 0; continue }
        if (d == 0 && ch == "\047") { q = 1; out = out ch; i++; continue }
        if (d == 0 && c == "--") { while (i <= n && substr(s, i, 1) != "\n") i++; out = out " "; continue }
        if (c == "/*") { d++; i += 2; continue }
        if (d > 0 && c == "*/") { d--; i += 2; if (d == 0) out = out " "; continue }
        if (d > 0) { i++; continue }
        out = out ch; i++
      }
      printf "%s", out
    }'
}

# temuan_execute <berkas> <app|audit|rme>: TD-01 (a), review keamanan F1-T14/T15 putaran 2. SQL
# dinamis di berkas migrasi ditolak kecuali bentuk templat docs/05-physical-schema.md §6.2 yang
# cocok persis (allowlist). Lexer SQL sederhana: literal '...' ('' di dalamnya), identifier "...",
# komentar -- dan /* */ bersarang, dollar-quote bertag. Tag dikenali umum ($...$ tanpa spasi/$,
# tanpa batas panjang, byte non-ASCII ikut; SRC-432) dan tag selain identifier ASCII <= 32 karakter
# adalah temuan (review keamanan TD-01: tag $é$ yang tak dikenali menelan EXECUTE). Lexer berjalan
# dengan LC_ALL=C (per byte); byte >= 0x80 dihitung karakter identifier seperti PostgreSQL.
# Isi dollar-quote diperiksa sebagai kode
# (badan DO/fungsi); dollar-quote yang ditutup saat lexer berada di literal/komentar/identifier
# (isi data dengan kutip tidak seimbang yang dapat menggeser batas literal) adalah temuan.
# Setiap kata EXECUTE di luar literal dan komentar wajib salah satu dari:
#   R1  CREATE TRIGGER ... FOR EACH ROW|STATEMENT EXECUTE FUNCTION|PROCEDURE ...
#   R2  GRANT/REVOKE ... EXECUTE ON ...                       (ON kata cadangan, bukan variabel)
#   R3  (hanya db/migrations/audit) EXECUTE format('<bentuk §6.2 persis>', <argumen>); dengan
#       argumen hanya identifier, angka, literal, || + - , ::, dan panggilan to_char(...); format
#       ditutup langsung oleh ";" (tanpa || atau USING setelahnya). %I/%L mengutip nilai argumen,
#       sehingga argumen tidak dapat mengubah bentuk pernyataan.
# Selain itu ditolak: literal E'...' dan U&'...' (escape yang menggeser lexer), pengaturan
# standard_conforming_strings/backslash_quote, dan fungsi bernama format/to_char (pembayang
# fungsi yang dipakai R3). Event trigger runtime (TD-01 b, KEPUTUSAN-158) bukan bagian pemeriksa ini.
temuan_execute() {
  LC_ALL=C awk -v sistem="$2" '
    function idch(c) { return c != "" && (c ~ /[A-Za-z0-9_$]/ || c > "\177") }
    function emitc(c) {
      if (c ~ /^[ \t\r\n]$/) {
        if (norm == "" || substr(norm, length(norm), 1) == " ") return
        c = " "
      }
      norm = norm c; mask = mask "c"
    }
    function lompat(j) { while (substr(norm, j, 1) == " ") j++; return j }
    function templat(q,    j, m, c, lit, dep, id) {
      j = lompat(q)
      if (tolower(substr(norm, j, 6)) != "format" || idch(substr(norm, j + 6, 1))) return 0
      j = lompat(j + 6)
      if (substr(norm, j, 1) != "(") return 0
      j = lompat(j + 1)
      if (substr(norm, j, 1) != "\047" || substr(mask, j, 1) != "l") return 0
      lit = ""; j++
      while (1) {
        c = substr(norm, j, 1)
        if (substr(mask, j, 1) != "l") return 0
        if (c == "\047") {
          if (substr(norm, j + 1, 1) == "\047" && substr(mask, j + 1, 1) == "l") { lit = lit c; j += 2; continue }
          j++; break
        }
        lit = lit c; j++
      }
      if (lit != F1 && lit != F2 && lit != F3) return 0
      dep = 0
      while (1) {
        c = substr(norm, j, 1)
        if (c == "") return 0
        if (substr(mask, j, 1) == "l") { j++; continue }
        if (c ~ /^[ ,|+:0-9-]$/) { j++; continue }
        if (c ~ /^[A-Za-z_]$/) {
          id = ""
          while (substr(norm, j, 1) ~ /^[A-Za-z0-9_]$/ && substr(mask, j, 1) == "c") { id = id substr(norm, j, 1); j++ }
          m = lompat(j)
          if (substr(norm, m, 1) == "(") {
            if (tolower(id) != "to_char") return 0
            dep++; j = m + 1
          }
          continue
        }
        if (c == ")") { j++; if (dep == 0) break; dep--; continue }
        return 0
      }
      j = lompat(j)
      return substr(norm, j, 1) == ";"
    }
    { s = s $0 "\n" }
    END {
      F1 = "CREATE TABLE audit.%I PARTITION OF audit.%I FOR VALUES FROM (%L) TO (%L)"
      F2 = "CREATE TRIGGER %I BEFORE UPDATE OR DELETE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()"
      F3 = "CREATE TRIGGER %I BEFORE TRUNCATE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()"
      n = length(s); i = 1; st = "c"; d = 0; cd = 0; norm = ""; mask = ""; ne = 0
      while (i <= n) {
        ch = substr(s, i, 1)
        if (d > 0 && ch == "$") {
          tk = "$" tag[d] "$"
          if (substr(s, i, length(tk)) == tk) {
            if (st != "c") {
              print "dollar-quote " tk " ditutup di dalam literal/komentar/identifier (kutip tidak seimbang; isi dollar-quote diperiksa sebagai kode, TD-01)"
              st = "c"; cd = 0
            }
            d--; emitc(" "); i += length(tk); continue
          }
        }
        if (st == "l") {
          norm = norm ch; mask = mask "l"
          if (ch == "\047") {
            if (substr(s, i + 1, 1) == "\047") { norm = norm ch; mask = mask "l"; i += 2; continue }
            st = "c"
          }
          i++; continue
        }
        if (st == "i") {
          if (ch == "\"") {
            if (substr(s, i + 1, 1) == "\"") { norm = norm "\"\""; mask = mask "ii"; i += 2; continue }
            st = "c"; norm = norm "\""; mask = mask "c"
          } else { norm = norm ch; mask = mask "i" }
          i++; continue
        }
        if (st == "lc") { if (ch == "\n") { st = "c"; emitc(" ") } i++; continue }
        c2 = substr(s, i, 2)
        if (st == "bc") {
          if (c2 == "/*") { cd++; i += 2; continue }
          if (c2 == "*/") { cd--; i += 2; if (cd == 0) { st = "c"; emitc(" ") } continue }
          i++; continue
        }
        if (c2 == "--") { st = "lc"; i += 2; continue }
        if (c2 == "/*") { st = "bc"; cd = 1; i += 2; continue }
        pv = (i > 1) ? substr(s, i - 1, 1) : ""
        pv2 = (i > 2) ? substr(s, i - 2, 1) : ""
        if (ch == "\047") {
          if ((pv == "E" || pv == "e") && pv2 !~ /^[A-Za-z_$]$/)
            print "literal E\047...\047 (escape backslash) dilarang di berkas migrasi (TD-01)"
          if (pv == "&" && (pv2 == "U" || pv2 == "u"))
            print "literal U&\047...\047 (escape unicode) dilarang di berkas migrasi (TD-01)"
          st = "l"; norm = norm ch; mask = mask "l"; i++; continue
        }
        if (ch == "\"") { st = "i"; norm = norm "\""; mask = mask "c"; i++; continue }
        if (ch == "$" && !idch(pv)) {
          # Tag umum tanpa batas panjang (PostgreSQL menerima huruf non-ASCII di tag); dikenali
          # lebih luas dari PostgreSQL supaya tidak ada dollar-quote nyata yang terlewat.
          rest = substr(s, i)
          if (match(rest, /^\$[^$ \t\r\n]*\$/)) {
            d++; tag[d] = substr(rest, 2, RLENGTH - 2)
            if (tag[d] != "" && (tag[d] !~ /^[A-Za-z_][A-Za-z0-9_]*$/ || length(tag[d]) > 32))
              print "tag dollar-quote $" tag[d] "$ dilarang (hanya identifier ASCII <= 32 karakter, TD-01)"
            emitc(" "); i += RLENGTH; continue
          }
        }
        if ((ch == "E" || ch == "e") && !idch(pv) && toupper(substr(s, i, 7)) == "EXECUTE" && !idch(substr(s, i + 7, 1))) {
          ne++; pos[ne] = length(norm) + 1; norm = norm "EXECUTE"; mask = mask "ccccccc"; i += 7; continue
        }
        emitc(ch); i++
      }
      if (st != "c" || d > 0) print "berkas berakhir di dalam literal/komentar/identifier/dollar-quote (tidak seimbang, TD-01)"
      u = toupper(norm)
      if (u ~ /STANDARD_CONFORMING_STRINGS|BACKSLASH_QUOTE/)
        print "memuat standard_conforming_strings/backslash_quote (mengubah arti literal, TD-01)"
      if (u ~ /(FUNCTION|RENAME TO) +("?[A-Z_][A-Z0-9_]*"? *\. *)?"?(FORMAT|TO_CHAR)"? *[(; ]/)
        print "membuat/menamai fungsi format atau to_char (membayangi fungsi templat §6.2, TD-01)"
      for (k = 1; k <= ne; k++) {
        p = pos[k]
        a = p - 40; if (a < 1) a = 1
        pre = toupper(substr(norm, a, p - a))
        post = toupper(substr(norm, p + 7, 12))
        if (pre ~ /FOR EACH (ROW|STATEMENT) $/ && post ~ /^ (FUNCTION|PROCEDURE) /) continue
        if (post ~ /^ ON /) continue
        if (sistem == "audit" && templat(p + 7)) continue
        print "EXECUTE di luar allowlist templat §6.2 (SQL dinamis dilarang, TD-01): " substr(norm, p, 90)
      }
    }' "$1"
}

# temuan_statis <direktori> <app|audit|rme>: mencetak satu baris per temuan (kosong = bersih).
temuan_statis() {
  local dir="$1" sistem="$2" f nama penjaga datar bersih teks lit versi semua_versi="" pertama
  pertama="$(find "$dir" -maxdepth 1 -name '*.sql' -exec basename {} \; | sort | sed -n '1p')"
  for f in "$dir"/* "$dir"/.[!.]*; do
    [ -e "$f" ] || continue
    nama="$(basename "$f")"
    [ "$nama" = ".gitkeep" ] && continue
    if [ ! -f "$f" ]; then
      echo "$nama: bukan berkas biasa"
      continue
    fi
    # Nama: <versi 14 digit>_<deskripsi snake_case>.sql; tanpa .up/.down (maju saja, ADR-019).
    if ! cocok "$nama" -Eq '^[0-9]{14}_[a-z0-9]+(_[a-z0-9]+)*\.sql$'; then
      echo "$nama: nama bukan <versi 14 digit>_<snake_case>.sql (ADR-001; maju saja tanpa .up/.down, ADR-019)"
      continue
    fi
    versi="${nama%%_*}"
    case " $semua_versi " in *" $versi "*) echo "$nama: versi $versi ganda" ;; esac
    semua_versi="$semua_versi $versi"
    # sqlx menjalankan berkas tanpa transaksi bila diawali "-- no-transaction" (SRC-399); penjaga
    # SET LOCAL dan atomisitas migrasi bergantung pada transaksi.
    if cocok "$(sed -n '1p' "$f")" -q '^-- no-transaction'; then
      echo "$nama: diawali -- no-transaction (migrasi wajib dalam transaksi, §11.2)"
    fi
    # Penjaga (§11.2): pernyataan pertama blok DO yang memeriksa current_user terhadap pemilik,
    # diikuti SET LOCAL lock_timeout dan statement_timeout.
    penjaga="$(awk '
      s == 0 && /^[[:space:]]*(--.*)?$/ { next }
      s == 0 && /^DO \$\$[[:space:]]*$/ { s = 1; print; next }
      s == 0 { print "<<BUKAN-PENJAGA>>"; exit }
      s == 1 { print; if ($0 ~ /^END \$\$;[[:space:]]*$/) s = 2; next }
      s == 2 && /^[[:space:]]*(--.*)?$/ { next }
      s == 2 { print; n++; if (n == 2) exit }
    ' "$f")"
    if cocok "$penjaga" -q '<<BUKAN-PENJAGA>>' || ! cocok "$penjaga" -q '^END \$\$;'; then
      echo "$nama: pernyataan pertama bukan blok penjaga DO \$\$ ... END \$\$; (§11.2)"
    else
      if ! cocok "$penjaga" -q 'current_user' ||
        ! cocok "$penjaga" -q "RAISE EXCEPTION 'migration must run as"; then
        echo "$nama: penjaga tidak memeriksa current_user dengan pesan 'migration must run as' (§11.2)"
      fi
      case "$sistem" in
        app) cocok "$penjaga" -q "'rs_migration'" || echo "$nama: penjaga tidak memeriksa rs_migration" ;;
        rme) cocok "$penjaga" -q "'rme_migration'" || echo "$nama: penjaga tidak memeriksa rme_migration" ;;
        audit)
          if ! cocok "$penjaga" -q "util.fn_audit_role('audit_migration')" &&
            ! { cocok "$penjaga" -q "'rs_audit_migration'" &&
              cocok "$penjaga" -q "'rme_audit_migration'"; }; then
            echo "$nama: penjaga tidak memeriksa util.fn_audit_role('audit_migration') (§11.2)"
          fi
          ;;
      esac
      if ! cocok "$penjaga" -q "^SET LOCAL lock_timeout = '5s';" ||
        ! cocok "$penjaga" -q "^SET LOCAL statement_timeout = '15min';"; then
        echo "$nama: penjaga tidak diikuti SET LOCAL lock_timeout = '5s'; dan SET LOCAL statement_timeout = '15min'; (§11.2)"
      fi
    fi
    # Penjaga urutan berkas lanjutan (review DBA F1-T14/T15 butir 3b): setiap berkas selain berkas
    # pertama direktori menolak dijalankan bila _sqlx_migrations sudah memuat versi lebih besar;
    # literal versi di penjaga wajib sama dengan versi nama berkas.
    if [ "$nama" != "$pertama" ]; then
      if ! cocok "$penjaga" -Eq "_sqlx_migrations WHERE version > $versi\)"; then
        echo "$nama: penjaga lanjutan tanpa pemeriksaan urutan '_sqlx_migrations WHERE version > $versi)' (literal = versi nama berkas)"
      fi
      literal_urut="$(cocok "$penjaga" -Eo '_sqlx_migrations WHERE version > [0-9]+' || true)"
      if [ -n "$literal_urut" ] && cocok "$literal_urut" -Evq " $versi\$"; then
        echo "$nama: literal versi penjaga urutan berbeda dari versi nama berkas $versi"
      fi
    fi
    # T-23 (§11.4, KEPUTUSAN-158) dan pengerasan review keamanan F1-T14/T15: pola dicari pada teks
    # mentah DAN teks tanpa komentar (-- dan /* */ bersarang) dengan spasi dinormalkan, sehingga
    # komentar di antara kata kunci tidak meloloskan pola. Literal string (setelah penggabungan
    # 'a' || 'b', tanpa literal COMMENT ON ... IS) diperiksa untuk SQL dinamis. SQL dinamis yang
    # lebih rumit (chr(), concat(), format('%s'), EXECUTE $q$...$q$, E'\x..') ditangani allowlist
    # EXECUTE TD-01 (a) (temuan_execute). Allowlist itu sebaik lexer-nya: review keamanan TD-01
    # membuktikan tag dollar-quote non-ASCII ($é$) yang tidak dikenali lexer dapat menelan EXECUTE,
    # sehingga tag dikenali umum dan tag selain identifier ASCII <= 32 karakter ditolak (aturan tag:
    # https://www.postgresql.org/docs/18/sql-syntax-lexical.html, SRC-432). Kontrol runtime tetap
    # event trigger (KEPUTUSAN-158) + test katalog T-08.
    datar="$(tr '\n\t\r' '   ' <"$f" | tr -s ' ')"
    bersih="$(tanpa_komentar <"$f" | tr '\n\t\r' '   ' | tr -s ' ')"
    for teks in "$datar" "$bersih"; do
      if cocok "$teks" -Eiq 'DISABLE TRIGGER'; then echo "$nama: memuat DISABLE TRIGGER (T-23, §11.4)"; fi
      if cocok "$teks" -Eiq 'ENABLE (REPLICA|ALWAYS) TRIGGER'; then echo "$nama: memuat ENABLE REPLICA/ALWAYS TRIGGER (trigger tidak terpicu pada sesi biasa, T-23)"; fi
      if cocok "$teks" -Eiq '(DROP|ALTER) TRIGGER (IF EXISTS )?"?tg_[a-z0-9_]*_(reject_[a-z0-9_]*|guard_delete|one_way|effective_lock|no_backdate|published_lock|single_source)\b'; then
        echo "$nama: memuat DROP/ALTER TRIGGER atas trigger penjaga (T-23, §11.4)"
      fi
      # Penjaga jurnal dan katalog (review DBA US-803 N2): trigger keseimbangan dan kunci kolom tidak dapat dilepas, diubah,
      # atau diganti; constraint tidak dapat diubah sifat tundanya; fungsinya tidak dapat dihapus, dan hanya dapat diubah
      # atau diganti di migrasi util yang direview (aturan yang sama dengan fungsi util, §11.4).
      if cocok "$teks" -Eiq '(DROP|ALTER|OR REPLACE|OR REPLACE CONSTRAINT) TRIGGER (IF EXISTS )?"?tg_[a-z0-9_]*_(balanced|immutable_[a-z0-9_]+)\b'; then
        echo "$nama: memuat DROP/ALTER/REPLACE TRIGGER atas trigger keseimbangan atau kunci kolom (T-23, §11.4)"
      fi
      if cocok "$teks" -Eiq 'ALTER CONSTRAINT'; then echo "$nama: memuat ALTER CONSTRAINT (dapat mengubah sifat tunda atau penegakan constraint)"; fi
      if cocok "$teks" -Eiq 'DROP (FUNCTION|ROUTINE) [^;]*\bfn_(journal_entry_balanced|catalog_immutable_columns)\b'; then
        echo "$nama: memuat DROP FUNCTION penjaga app (fn_journal_entry_balanced/fn_catalog_immutable_columns)"
      fi
      if ! cocok "$nama" -Eq '^[0-9]{14}_util_[a-z0-9_]+\.sql$' &&
        cocok "$teks" -Eiq '(ALTER|OR REPLACE) (FUNCTION|ROUTINE) ("?app"? ?\. ?)?"?fn_(journal_entry_balanced|catalog_immutable_columns)\b'; then
        echo "$nama: mengubah fungsi penjaga app di luar berkas *_util_*.sql (§11.4)"
      fi
      if cocok "$teks" -Eiq 'replication_role'; then echo "$nama: memuat session_replication_role (mematikan trigger, T-23)"; fi
      if cocok "$teks" -Eiq 'set_config'; then echo "$nama: memuat set_config (pengaturan sesi dinamis dilarang di migrasi)"; fi
      if cocok "$teks" -Eiq 'DROP FUNCTION (IF EXISTS )?"?util"?\.'; then echo "$nama: memuat DROP FUNCTION util.* (CASCADE melepas trigger penjaga)"; fi
      if cocok "$teks" -Eiq '(DROP|ALTER) SCHEMA'; then echo "$nama: memuat DROP/ALTER SCHEMA (skema dikelola bootstrap db/roles)"; fi
      if ! cocok "$nama" -Eq '^[0-9]{14}_util_[a-z0-9_]+\.sql$' &&
        cocok "$teks" -Eiq '(ALTER FUNCTION|CREATE OR REPLACE FUNCTION) "?util"?\.'; then
        echo "$nama: mengubah fungsi util di luar berkas *_util_*.sql (§11.4: penggantian fungsi penjaga hanya di migrasi util yang direview)"
      fi
    done
    # TD-01 (a): SQL dinamis hanya bentuk templat §6.2 (nama berkas sudah lolos pola di atas).
    temuan_execute "$f" "$sistem" | sed "s|^|$nama: |"
    while IFS= read -r lit; do
      [ -n "$lit" ] || continue
      if cocok "$lit" -Eiq 'ABLE TRIGGER|REPLICA TRIGGER|ALWAYS TRIGGER|(DROP|ALTER) TRIGGER|(DROP|ALTER) FUNCTION|(DROP|ALTER) SCHEMA|replication_role'; then
        echo "$nama: literal string SQL dinamis memuat perintah terlarang: $lit"
      elif cocok "$lit" -Eiq 'trigger|util\.' && ! cocok "$lit" -Eiq "^'[[:space:]]*CREATE (OR REPLACE )?TRIGGER "; then
        echo "$nama: literal string memuat TRIGGER/util. di luar teks CREATE TRIGGER: $lit"
      fi
    done <<LIT
$(printf '%s\n' "$bersih" | sed -E "s/COMMENT ON [^;']* IS '([^']|'')*'/COMMENT/g" |
  sed -E ":a
s/'(([^']|'')*)' *\|\| *'(([^']|'')*)'/'\1\3'/
ta" | grep -Eo "'([^']|'')*'" || true)
LIT
  done
}

statis() {
  local sistem t
  for sistem in app audit rme; do
    t="$(temuan_statis "db/migrations/$sistem" "$sistem" | sort -u)"
    if [ -n "$t" ]; then
      tandai gagal "statis db/migrations/$sistem: $t"
    else
      tandai lulus "statis db/migrations/$sistem: nama, maju saja, penjaga di awal berkas, T-23 ($(find "db/migrations/$sistem" -maxdepth 1 -name '*.sql' | wc -l | tr -d ' ') berkas)"
    fi
  done
}

# statis_negatif: pemeriksa teks wajib menolak berkas rusak buatan.
PENJAGA_APP="DO \$\$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
END \$\$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';"
statis_negatif() {
  local no=0 d t
  kasus_lanjutan() { # kasus_lanjutan <label> <isi berkas kedua> <pola temuan>
    no=$((no + 1))
    d="$KERJA/statis-neg-$no"
    mkdir -p "$d"
    printf '%s\n' "$PENJAGA_APP" >"$d/20990101000000_util_awal.sql"
    printf '%s\n' "$2" >"$d/20990101000002_lanjutan.sql"
    t="$(temuan_statis "$d" app)"
    if cocok "$t" -q -- "$3"; then
      tandai lulus "NEG statis: $1"
    else
      tandai gagal "NEG statis: $1 tidak terdeteksi (temuan: ${t:-kosong})"
    fi
  }
  kasus() { # kasus <label> <sistem> <nama berkas> <isi> <pola temuan>
    no=$((no + 1))
    d="$KERJA/statis-neg-$no"
    mkdir -p "$d"
    printf '%s\n' "$4" >"$d/$3"
    t="$(temuan_statis "$d" "$2")"
    if cocok "$t" -q -- "$5"; then
      tandai lulus "NEG statis: $1"
    else
      tandai gagal "NEG statis: $1 tidak terdeteksi (temuan: ${t:-kosong})"
    fi
  }
  kasus "berkas tanpa penjaga" app 20990101000000_tanpa_penjaga.sql "CREATE TABLE app.x (id uuid);" "bukan blok penjaga"
  kasus "penjaga memeriksa role sistem lain" app 20990101000000_role_salah.sql "${PENJAGA_APP//rs_migration/rme_migration}" "tidak memeriksa rs_migration"
  kasus "penjaga tanpa SET LOCAL batas waktu" app 20990101000000_tanpa_batas.sql "$(printf '%s\n' "$PENJAGA_APP" | sed '/SET LOCAL/d')
CREATE TABLE app.x (id uuid);" "tidak diikuti SET LOCAL"
  kasus "penjaga audit tanpa fn_audit_role" audit 20990101000000_audit.sql "${PENJAGA_APP//rs_migration/rs_audit_migration}" "fn_audit_role"
  kasus "DISABLE TRIGGER ALL" app 20990101000000_matikan.sql "$PENJAGA_APP
ALTER TABLE app.x
  disable  trigger ALL;" "DISABLE TRIGGER"
  kasus "DROP TRIGGER IF EXISTS penjaga" app 20990101000000_lepas.sql "$PENJAGA_APP
DROP TRIGGER IF EXISTS tg_journal_line_reject_ud ON app.journal_line;" "DROP/ALTER TRIGGER"
  kasus "ALTER TRIGGER penjaga (ganti nama)" app 20990101000000_ganti.sql "$PENJAGA_APP
ALTER TRIGGER tg_data_key_one_way ON app.data_key RENAME TO x;" "DROP/ALTER TRIGGER"
  kasus "session_replication_role" app 20990101000000_replika.sql "$PENJAGA_APP
SET LOCAL session_replication_role = replica;" "session_replication_role"
  kasus "berkas -- no-transaction" app 20990101000000_tanpa_tx.sql "-- no-transaction
$PENJAGA_APP" "no-transaction"
  kasus "migrasi reversible .up.sql" app 20990101000000_balik.up.sql "$PENJAGA_APP" "maju saja"
  kasus "nama bukan snake_case" app 20990101000000_BuatTabel.sql "$PENJAGA_APP" "snake_case"
  kasus "berkas bukan .sql di direktori migrasi" app catatan.txt "x" "nama bukan"
  # Bentuk pengakalan T-23 dari review keamanan F1-T14/T15 (Medium).
  kasus "DISABLE/**/TRIGGER" app 20990101000000_k1.sql "$PENJAGA_APP
ALTER TABLE app.x DISABLE/**/TRIGGER ALL;" "DISABLE TRIGGER"
  kasus "DISABLE -- komentar baris TRIGGER" app 20990101000000_k2.sql "$PENJAGA_APP
ALTER TABLE app.x DISABLE -- c
TRIGGER ALL;" "DISABLE TRIGGER"
  kasus "EXECUTE 'DIS'||'ABLE TRIGGER ALL'" app 20990101000000_k3.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE 'ALTER TABLE app.x DIS'||'ABLE TRIGGER ALL'; END \$x\$;" "literal string SQL dinamis"
  kasus "DROP TRIGGER/**/tg_x_reject_ud" app 20990101000000_k4.sql "$PENJAGA_APP
DROP TRIGGER/**/tg_x_reject_ud ON app.x;" "DROP/ALTER TRIGGER atas trigger penjaga"
  kasus "ENABLE REPLICA TRIGGER" app 20990101000000_k5.sql "$PENJAGA_APP
ALTER TABLE app.x ENABLE REPLICA TRIGGER tg_x_reject_ud;" "ENABLE REPLICA/ALWAYS TRIGGER"
  kasus "DROP FUNCTION util.fn_reject_modification() CASCADE" app 20990101000000_k6.sql "$PENJAGA_APP
DROP FUNCTION util.fn_reject_modification() CASCADE;" "DROP FUNCTION util"
  kasus "set_config('session_'||'replication_role', ...)" app 20990101000000_k7.sql "$PENJAGA_APP
SELECT set_config('session_'||'replication_role', 'replica', true);" "set_config"
  kasus "literal gabungan replication_role (tanpa set_config)" app 20990101000000_k8.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE 'SET LOCAL session_'||'replication_role = replica'; END \$x\$;" "literal string SQL dinamis"
  kasus "CREATE OR REPLACE FUNCTION util di berkas bukan util" app 20990101000000_tabel_x.sql "$PENJAGA_APP
CREATE OR REPLACE FUNCTION util.fn_reject_modification() RETURNS trigger LANGUAGE plpgsql AS \$f\$ BEGIN RETURN NULL; END \$f\$;" "di luar berkas \*_util_\*.sql"
  kasus "ALTER FUNCTION util di berkas bukan util" app 20990101000000_tabel_y.sql "$PENJAGA_APP
ALTER FUNCTION util.fn_guard_log_delete() SECURITY DEFINER;" "di luar berkas \*_util_\*.sql"
  kasus "DROP SCHEMA util CASCADE" app 20990101000000_k9.sql "$PENJAGA_APP
DROP SCHEMA util CASCADE;" "DROP/ALTER SCHEMA"
  kasus "format() dengan literal DROP TRIGGER" app 20990101000000_k10.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('DROP TRIGGER %I ON app.x', 'tg_x_' || 'reject_ud'); END \$x\$;" "literal string SQL dinamis"
  kasus "literal util. di luar CREATE TRIGGER" app 20990101000000_k11.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE 'COMMENT ON FUNCTION ' || 'util.fn_x() IS NULL'; END \$x\$;" "TRIGGER/util. di luar teks CREATE TRIGGER"
  # Review DBA US-803 N2: penjaga jurnal dan katalog.
  local tr_n2="TRIGGER atas trigger keseimbangan" fn_n2="mengubah fungsi penjaga app" drop_n2="DROP FUNCTION penjaga app"
  kasus "N2 DROP TRIGGER keseimbangan kepala" app 20990101000000_n2a.sql "$PENJAGA_APP
DROP TRIGGER IF EXISTS tg_journal_entry_balanced ON app.journal_entry;" "$tr_n2"
  kasus "N2 DROP/**/TRIGGER keseimbangan baris bertanda kutip" app 20990101000000_n2b.sql "$PENJAGA_APP
DROP/**/TRIGGER \"tg_journal_line_balanced\" ON app.journal_line;" "$tr_n2"
  kasus "N2 ALTER TRIGGER kunci kolom" app 20990101000000_n2c.sql "$PENJAGA_APP
ALTER TRIGGER tg_journal_account_immutable_identity ON app.journal_account RENAME TO x;" "$tr_n2"
  kasus "N2 DROP TRIGGER kunci kolom katalog" app 20990101000000_n2d.sql "$PENJAGA_APP
DROP TRIGGER tg_service_type_immutable_code ON app.service_type;" "$tr_n2"
  kasus "N2 CREATE OR REPLACE TRIGGER kunci kolom" app 20990101000000_n2e.sql "$PENJAGA_APP
CREATE OR REPLACE TRIGGER tg_partner_service_offer_immutable_ids BEFORE UPDATE ON app.x FOR EACH ROW EXECUTE FUNCTION app.fn_x();" "$tr_n2"
  kasus "N2 ALTER CONSTRAINT" app 20990101000000_n2f.sql "$PENJAGA_APP
ALTER TABLE app.journal_line ALTER /* c */ CONSTRAINT fk_x NOT ENFORCED;" "memuat ALTER CONSTRAINT"
  local f_n2
  for f_n2 in fn_journal_entry_balanced fn_catalog_immutable_columns; do
    kasus "N2 CREATE OR REPLACE $f_n2" app 20990101000000_n2g.sql "$PENJAGA_APP
CREATE OR REPLACE FUNCTION app.$f_n2() RETURNS trigger LANGUAGE plpgsql AS \$f\$ BEGIN RETURN NULL; END \$f\$;" "$fn_n2"
    kasus "N2 CREATE OR REPLACE $f_n2 tanpa skema" app 20990101000000_n2h.sql "$PENJAGA_APP
CREATE OR REPLACE FUNCTION $f_n2() RETURNS trigger LANGUAGE plpgsql AS \$f\$ BEGIN RETURN NULL; END \$f\$;" "$fn_n2"
    kasus "N2 ALTER FUNCTION $f_n2 bertanda kutip" app 20990101000000_n2i.sql "$PENJAGA_APP
ALTER FUNCTION \"app\".\"$f_n2\"() SECURITY DEFINER;" "$fn_n2"
    kasus "N2 ALTER ROUTINE $f_n2" app 20990101000000_n2j.sql "$PENJAGA_APP
ALTER ROUTINE app . $f_n2() RENAME TO x;" "$fn_n2"
    kasus "N2 DROP FUNCTION $f_n2 dalam daftar" app 20990101000000_n2k.sql "$PENJAGA_APP
DROP FUNCTION app.fn_x(), app.$f_n2() CASCADE;" "$drop_n2"
    kasus "N2 DROP $f_n2 tetap ditolak di berkas util" app 20990101000000_util_n2l.sql "$PENJAGA_APP
DROP ROUTINE app.$f_n2() CASCADE;" "$drop_n2"
    # Positif: migrasi util yang direview tetap dapat mengganti fungsi penjaga (§11.4).
    no=$((no + 1))
    d="$KERJA/statis-neg-$no"
    mkdir -p "$d"
    printf '%s\n' "$PENJAGA_APP
CREATE OR REPLACE FUNCTION app.$f_n2() RETURNS trigger LANGUAGE plpgsql AS \$f\$ BEGIN RETURN NULL; END \$f\$;" >"$d/20990101000000_util_n2m.sql"
    t="$(temuan_statis "$d" app)"
    if [ -z "$t" ]; then
      tandai lulus "POS statis: N2 CREATE OR REPLACE $f_n2 di berkas util tidak ditolak"
    else
      tandai gagal "POS statis: N2 CREATE OR REPLACE $f_n2 di berkas util ditolak: $t"
    fi
  done
  # Penjaga urutan berkas lanjutan (butir 3b): dua berkas, berkas kedua rusak.
  kasus_lanjutan "berkas lanjutan tanpa pemeriksaan urutan" "$PENJAGA_APP" "penjaga lanjutan tanpa pemeriksaan urutan"
  kasus_lanjutan "literal versi penjaga urutan berbeda dari nama berkas" \
    "$(sed 's/@VERSI@/20990101000001/g' db/test/templat-penjaga-lanjutan-app.sql)" "literal versi penjaga urutan berbeda"
  # TD-01 (a): SQL dinamis di luar templat §6.2 ditolak. Tujuh bentuk yang lolos pemeriksa lama
  # (review keamanan F1-T14/T15 putaran 2), lalu pengakalan atas allowlist itu sendiri.
  local tmpl_tr="CREATE TRIGGER %I BEFORE TRUNCATE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()"
  local ex="EXECUTE di luar allowlist"
  kasus "TD-01 EXECUTE dollar-quote" app 20990101000000_d1.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE \$q\$ALTER TABLE app.x DIS\$q\$ || \$q\$ABLE TRIGGER ALL\$q\$; END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE chr()" app 20990101000000_d2.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE 'ALTER TABLE app.x ' || chr(68) || 'ISABLE ' || chr(84) || 'RIGGER ALL'; END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE concat()" app 20990101000000_d3.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE concat('ALTER TABLE app.x DIS', 'ABLE TRIG', 'GER ALL'); END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE format('%s')" app 20990101000000_d4.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('ALTER TABLE app.x %sABLE %sGER ALL', 'DIS', 'TRIG'); END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE E'\\x..'" app 20990101000000_d5.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE E'ALTER TABLE app.x \\x44ISABLE \\x54RIGGER ALL'; END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE convert_from(decode())" app 20990101000000_d6.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE convert_from(decode('414c544552205441424c45', 'hex'), 'UTF8'); END \$x\$;" "$ex"
  kasus "TD-01 EXECUTE variabel" app 20990101000000_d7.sql "$PENJAGA_APP
DO \$x\$ DECLARE v text; BEGIN v := 'SELECT 1'; EXECUTE v; END \$x\$;" "$ex"
  kasus "TD-01 templat §6.2 diikuti || chr()" audit 20990101000000_d8.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('$tmpl_tr', 'a', 'b') || chr(59) || 'SELECT 1'; END \$x\$;" "$ex"
  kasus "TD-01 templat §6.2 dengan argumen chr()" audit 20990101000000_d9.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('$tmpl_tr', chr(97), 'b'); END \$x\$;" "$ex"
  kasus "TD-01 templat §6.2 dengan USING" audit 20990101000000_d10.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('$tmpl_tr', 'a', 'b') USING 1; END \$x\$;" "$ex"
  kasus "TD-01 templat §6.2 dengan subquery argumen" audit 20990101000000_d11.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('$tmpl_tr', 'a', (SELECT 'b')); END \$x\$;" "$ex"
  kasus "TD-01 bentuk mirip templat (skema app, bukan persis §6.2)" audit 20990101000000_d12.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('${tmpl_tr//audit./app.}', 'a', 'b'); END \$x\$;" "$ex"
  kasus "TD-01 templat §6.2 di db/migrations/app (allowlist hanya audit)" app 20990101000000_d13.sql "$PENJAGA_APP
DO \$x\$ BEGIN EXECUTE format('$tmpl_tr', 'a', 'b'); END \$x\$;" "$ex"
  kasus "TD-01 variabel bernama function (bukan CREATE TRIGGER)" app 20990101000000_d14.sql "$PENJAGA_APP
DO \$x\$ DECLARE function text := 'SELECT 1'; BEGIN EXECUTE function; END \$x\$;" "$ex"
  kasus "TD-01 PREPARE/EXECUTE SQL" app 20990101000000_d15.sql "$PENJAGA_APP
PREPARE p AS SELECT 1;
EXECUTE p;" "$ex"
  kasus "TD-01 dollar-quote data berkutip tunggal (menggeser batas literal)" app 20990101000000_d16.sql "$PENJAGA_APP
SELECT \$d\$'\$d\$, '-- ';
DO \$y\$ BEGIN EXECUTE 'SELECT 1'; END \$y\$;" "dollar-quote \$d\$ ditutup di dalam literal"
  # Review keamanan TD-01 (High): tag dollar-quote yang tidak dikenali lexer menggeser batas literal.
  local poc_e="SELECT \$é\$'\$é\$;
DO \$\$ BEGIN EXECUTE 'ALTER TABLE app.job ' || chr(68) || 'ISABLE ' || chr(84) || 'RIGGER ALL'; END \$\$;
SELECT \$é\$'\$é\$;"
  local tag_p="t$(printf '%089d' 0)"
  local poc_p="SELECT \$$tag_p\$'\$$tag_p\$;
DO \$\$ BEGIN EXECUTE 'ALTER TABLE app.job ' || chr(68) || 'ISABLE ' || chr(84) || 'RIGGER ALL'; END \$\$;
SELECT \$$tag_p\$'\$$tag_p\$;"
  kasus "TD-01 tag dollar-quote non-ASCII \$é\$ tidak menelan EXECUTE" app 20990101000000_d23.sql "$PENJAGA_APP
$poc_e" "$ex"
  kasus "TD-01 tag dollar-quote non-ASCII \$é\$ ditolak" app 20990101000000_d24.sql "$PENJAGA_APP
$poc_e" "tag dollar-quote"
  kasus "TD-01 tag dollar-quote ASCII 90 karakter tidak menelan EXECUTE" app 20990101000000_d25.sql "$PENJAGA_APP
$poc_p" "$ex"
  kasus "TD-01 tag dollar-quote ASCII 33 karakter ditolak" app 20990101000000_d26.sql "$PENJAGA_APP
SELECT \$a23456789012345678901234567890123\$x\$a23456789012345678901234567890123\$;" "tag dollar-quote"
  kasus "TD-01 literal E'...' di luar EXECUTE" app 20990101000000_d17.sql "$PENJAGA_APP
SELECT E'\\x41';" "literal E'"
  kasus "TD-01 literal U&'...'" app 20990101000000_d18.sql "$PENJAGA_APP
SELECT U&'\\0041';" "literal U&'"
  kasus "TD-01 standard_conforming_strings" app 20990101000000_d19.sql "$PENJAGA_APP
SET LOCAL standard_conforming_strings = off;" "standard_conforming_strings"
  kasus "TD-01 fungsi pembayang format" app 20990101000000_d20.sql "$PENJAGA_APP
CREATE FUNCTION app.format(text) RETURNS text LANGUAGE sql AS \$f\$ SELECT \$1 \$f\$;" "fungsi format atau to_char"
  kasus "TD-01 ganti nama fungsi menjadi \"to_char\"" app 20990101000000_d21.sql "$PENJAGA_APP
ALTER FUNCTION app.f(date, text) RENAME TO \"to_char\";" "fungsi format atau to_char"
  kasus "TD-01 literal tidak tertutup" app 20990101000000_d22.sql "$PENJAGA_APP
SELECT 'abc;" "tidak seimbang"

  # Tanpa positif palsu (app): templat lanjutan resmi, trigger penolak statis (EXECUTE FUNCTION),
  # REVOKE/GRANT EXECUTE ON, kata EXECUTE di komentar, COMMENT berisi 'Trigger'.
  no=$((no + 1))
  d="$KERJA/statis-bersih-$no"
  mkdir -p "$d"
  printf '%s\n' "$PENJAGA_APP" >"$d/20990101000000_util_awal.sql"
  { sed 's/@VERSI@/20990101000002/g' db/test/templat-penjaga-lanjutan-app.sql
    cat <<'SQL'
-- EXECUTE di komentar baris tidak dihitung; /* EXECUTE /* bersarang */ */ juga tidak.
COMMENT ON TABLE app.x IS 'class:T module:uji -- Trigger penolak';
CREATE TRIGGER tg_x_reject_ud BEFORE UPDATE OR DELETE ON app.x
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_x_guard_delete BEFORE DELETE ON app.x
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('k', 'created_at', '{}', 'rs_privacy_worker');
REVOKE ALL ON FUNCTION app.fn_x() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION app.fn_x() TO rs_app;
SELECT "EXECUTE" FROM app.x;
DO $Tag_32_a567890123456789012345678$ BEGIN NULL; END $Tag_32_a567890123456789012345678$;
SQL
  } >"$d/20990101000002_tabel_x.sql"
  t="$(temuan_statis "$d" app)"
  if [ -z "$t" ]; then
    tandai lulus "statis tanpa positif palsu (app): templat penjaga lanjutan + CREATE TRIGGER ... EXECUTE FUNCTION + GRANT/REVOKE EXECUTE ON + EXECUTE di komentar/identifier"
  else
    tandai gagal "statis positif palsu (app): $t"
  fi
  # Tanpa positif palsu (audit): blok templat §6.2 persis (partisi + dua trigger penolak per partisi).
  no=$((no + 1))
  d="$KERJA/statis-bersih-$no"
  mkdir -p "$d"
  cp db/migrations/audit/20261119090000_util_shared_functions.sql "$d/"
  { sed 's/@VERSI@/20990101000002/g' db/test/templat-penjaga-lanjutan-audit.sql
    cat <<'SQL'
-- Templat docs/05-physical-schema.md §6.2 (KEPUTUSAN-100), disalin persis.
DO $$
DECLARE
  m date;
  p text;
BEGIN
  FOR m IN SELECT generate_series(date '2026-11-01', date '2029-12-01', interval '1 month')::date LOOP
    FOREACH p IN ARRAY ARRAY['audit_event', 'audit_event_subject'] LOOP
      EXECUTE format(
        'CREATE TABLE audit.%I PARTITION OF audit.%I FOR VALUES FROM (%L) TO (%L)',
        p || '_' || to_char(m, '"y"YYYY"m"MM'), p,
        to_char(m, 'YYYY-MM-DD') || ' 00:00:00+00',
        to_char(m + interval '1 month', 'YYYY-MM-DD') || ' 00:00:00+00');
      EXECUTE format('CREATE TRIGGER %I BEFORE UPDATE OR DELETE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()',
        'tg_' || p || '_' || to_char(m, '"y"YYYY"m"MM') || '_reject_ud', p || '_' || to_char(m, '"y"YYYY"m"MM'));
      EXECUTE format('CREATE TRIGGER %I BEFORE TRUNCATE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()',
        'tg_' || p || '_' || to_char(m, '"y"YYYY"m"MM') || '_reject_truncate', p || '_' || to_char(m, '"y"YYYY"m"MM'));
    END LOOP;
  END LOOP;
END $$;
SQL
  } >"$d/20990101000002_partisi.sql"
  t="$(temuan_statis "$d" audit)"
  if [ -z "$t" ]; then
    tandai lulus "statis tanpa positif palsu (audit): blok templat §6.2 persis (CREATE TABLE PARTITION OF + dua CREATE TRIGGER lewat EXECUTE format)"
  else
    tandai gagal "statis positif palsu (audit): $t"
  fi
}

# ---------------------------------------------------------------------------------------------
# 2. Kontainer dan helper psql
# ---------------------------------------------------------------------------------------------
psql_su() { # psql_su <database> [opsi psql...] (SQL dari stdin), sebagai superuser lewat soket
  local db="$1"
  shift
  docker exec -i -u postgres "$CONTAINER" psql -X -q -v ON_ERROR_STOP=1 -U postgres -d "$db" "$@"
}
psql_as() { # psql_as <role> <database> [opsi psql...]: login sungguhan lewat soket lokal (trust)
  local role="$1" db="$2"
  shift 2
  docker exec -i -u postgres "$CONTAINER" psql -X -q -v ON_ERROR_STOP=1 -U "$role" -d "$db" "$@"
}

tunggu_siap() {
  local i
  for i in $(seq 1 90); do
    if docker exec "$CONTAINER" pg_isready -q -h 127.0.0.1 -U postgres >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "PostgreSQL di kontainer $CONTAINER tidak siap dalam 90 detik" >&2
  return 1
}

# potret: katalog yang wajib tidak berubah oleh percobaan yang ditolak dan oleh migrasi ulang.
potret() {
  local db
  psql_su postgres -At <<'SQL'
SET search_path = pg_catalog, pg_temp;
SELECT 'role', rolname, rolsuper, rolinherit, rolcreaterole, rolcreatedb, rolcanlogin, rolreplication, rolbypassrls, rolconnlimit
  FROM pg_roles WHERE rolname !~ '^pg_' AND rolname !~ '^v-' ORDER BY rolname;
SELECT 'member', g.rolname, m.rolname, a.admin_option, a.inherit_option, a.set_option
  FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member
 WHERE m.rolname !~ '^v-' AND g.rolname !~ '^v-' ORDER BY 2, 3;
SELECT 'database', datname, pg_get_userbyid(datdba), datacl FROM pg_database ORDER BY datname;
SELECT 'paramacl', parname, paracl FROM pg_parameter_acl ORDER BY parname;
SQL
  for db in ruang_sehat ruang_sehat_audit rme_audit rme; do
    psql_su "$db" -At <<SQL
SET search_path = pg_catalog, pg_temp;
SELECT '$db', 'schema', nspname, pg_get_userbyid(nspowner), nspacl FROM pg_namespace ORDER BY nspname;
SELECT '$db', 'rel', n.nspname, c.relname, c.relkind, pg_get_userbyid(c.relowner), c.relacl, obj_description(c.oid, 'pg_class')
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname IN ('app', 'util', 'audit', 'audit_detached', 'ext') ORDER BY 3, 4;
SELECT '$db', 'proc', p.oid::regprocedure, pg_get_userbyid(p.proowner), p.proacl, p.prosecdef, p.proconfig, md5(p.prosrc)
  FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
 WHERE n.nspname IN ('app', 'util', 'audit', 'audit_detached') ORDER BY 3;
SELECT '$db', 'trigger', tgrelid::regclass, tgname, tgenabled, tgfoid::regproc FROM pg_trigger WHERE NOT tgisinternal ORDER BY 3, 4;
SQL
    psql_su "$db" -At <<SQL
SET search_path = pg_catalog, pg_temp;
SELECT format('SELECT %L, ''sqlx'', version, description, success, encode(checksum, ''hex'') FROM %I._sqlx_migrations ORDER BY version',
              '$db', n.nspname)
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relname = '_sqlx_migrations' \gexec
SQL
  done
}

# Peta sistem -> database:pemilik:admin OpenBao:search_path role dinamis (§3.2, §3.4).
TARGET="app:ruang_sehat:rs_migration:openbao_rs_admin:app
audit:ruang_sehat_audit:rs_audit_migration:openbao_rs_audit_admin:audit
audit:rme_audit:rme_audit_migration:openbao_rme_audit_admin:audit
rme:rme:rme_migration:openbao_rme_admin:app"

# buat_dinamis <admin> <db> <nama> <pemilik> <search_path> <pw> <dengan_set_role:ya|tidak>
# Meniru creation_statements OpenBao (§3.4) dijalankan role admin OpenBao sungguhan. Nilai dikirim
# lewat stdin (bukan argumen proses yang terlihat di daftar proses); nama dan password dibatasi ke
# karakter aman lalu tetap dikutip format(%I/%L).
buat_dinamis() {
  local admin="$1" db="$2" nama="$3" pemilik="$4" sp="$5" pw="$6" setrole="$7"
  if ! cocok "$nama$pemilik$sp" -Eq '^[a-z0-9_-]+$' || ! cocok "$pw" -Eq '^[0-9a-f]+$'; then
    echo "buat_dinamis: nama/password di luar karakter aman" >&2
    return 1
  fi
  {
    echo "SET client_min_messages = warning;"
    echo "SELECT format('CREATE ROLE %I WITH LOGIN PASSWORD %L VALID UNTIL %L NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS IN ROLE %I', '$nama', '$pw', (now() + interval '30 minutes')::text, '$pemilik') \\gexec"
    if [ "$setrole" = "ya" ]; then
      echo "SELECT format('ALTER ROLE %I SET role = %L', '$nama', '$pemilik') \\gexec"
    fi
    echo "SELECT format('ALTER ROLE %I SET search_path = %I', '$nama', '$sp') \\gexec"
  } | psql_as "$admin" "$db"
}
hapus_dinamis() { # hapus_dinamis <admin> <db> <nama>: revocation_statements OpenBao (§3.4)
  psql_as "$1" "$2" -v nama="$3" <<'SQL'
SELECT format('DROP ROLE IF EXISTS %I', :'nama') \gexec
SQL
}

# blok_migrasi <berkas> <penanda>: cetak teks di antara baris yang diawali "-- <penanda>-mulai" dan
# "-- <penanda>-selesai" (TD-2806, docs/coding-standards.md §7.6). Gagal (kode 3) bila penanda tidak
# muncul tepat sekali masing-masing atau urutannya terbalik; blok kosong diperiksa pemanggil. Penanda
# dicocokkan persis (boleh diikuti spasi dan catatan), bukan prefiks: "-- uji-mulai-lain" bukan penanda.
blok_migrasi() {
  awk -v p="$2" '
    BEGIN { m = "-- " p "-mulai"; s = "-- " p "-selesai" }
    $0 == m || index($0, m " ") == 1 { mulai++; if (di || selesai) rusak = 1; di = 1; next }
    $0 == s || index($0, s " ") == 1 { selesai++; if (!di) rusak = 1; di = 0; next }
    di { print }
    END { if (mulai != 1 || selesai != 1 || di || rusak) exit 3 }' "$1"
}

# Test negatif pemeriksa blok_migrasi dengan berkas buatan (tanpa kontainer).
printf '%s\n' 'SELECT 0;' '-- uji-mulai (catatan)' 'SELECT 1;' '-- uji-selesai' >"$KERJA/blok-baik.sql"
if [ "$(blok_migrasi "$KERJA/blok-baik.sql" uji)" = "SELECT 1;" ]; then
  tandai lulus "blok_migrasi: teks di antara penanda"
else
  tandai gagal "blok_migrasi: teks di antara penanda salah"
fi
printf '%s\n' '-- uji-mulai' 'SELECT 1;' >"$KERJA/blok-tanpa-selesai.sql"
printf '%s\n' '-- uji-mulai' 'SELECT 1;' '-- uji-selesai' '-- uji-mulai' 'SELECT 2;' '-- uji-selesai' >"$KERJA/blok-ganda.sql"
printf '%s\n' '-- uji-selesai' 'SELECT 1;' '-- uji-mulai' >"$KERJA/blok-terbalik.sql"
printf '%s\n' '-- uji-mulai-lain' 'SELECT 1;' '-- uji-selesai' >"$KERJA/blok-prefiks.sql"
for f in blok-tanpa-selesai blok-ganda blok-terbalik blok-prefiks; do
  if blok_migrasi "$KERJA/$f.sql" uji >/dev/null; then
    tandai gagal "NEG blok_migrasi: $f diterima"
  else
    tandai lulus "NEG blok_migrasi: $f ditolak"
  fi
done

# jalankan_test <database> <berkas test> [opsi psql...]: lib.sql + berkas; setiap "LULUS" dihitung.
# Baris "-- blok-migrasi: <variabel> <berkas migrasi> <penanda>" di berkas test meneruskan blok
# pernyataan berkas migrasi itu sebagai variabel psql (dipakai pg_temp.uji_pengisian, TD-2806).
jalankan_test() {
  local db="$1" file="$2" out n baris spes var berkas penanda lebih teks
  local blok=() dipakai=" "
  shift 2
  while IFS= read -r spes; do
    var="" berkas="" penanda="" lebih=""
    read -r var berkas penanda lebih <<<"$spes"
    if ! cocok "$var" -Eq '^[a-z][a-z0-9_]*$' || [ -n "$lebih" ] \
      || ! cocok "$berkas" -Eq '^db/migrations/(app|audit|rme)/[0-9]{14}_[a-z0-9_]+\.sql$' \
      || ! cocok "$penanda" -Eq '^[a-z0-9][a-z0-9-]*$' || [ ! -f "$berkas" ]; then
      tandai gagal "$file: baris blok-migrasi tidak sah: $spes"
      return 0
    fi
    if [[ "$dipakai" == *" $var "* ]]; then
      tandai gagal "$file: variabel blok-migrasi $var dipakai dua kali"
      return 0
    fi
    dipakai+="$var "
    if ! teks="$(blok_migrasi "$berkas" "$penanda")" || [ -z "${teks//[[:space:]]/}" ]; then
      tandai gagal "$file: blok $penanda di $berkas tidak ditemukan tepat sekali atau kosong"
      return 0
    fi
    blok+=(-v "$var=$teks")
  done < <(sed -n 's/^-- blok-migrasi: //p' "$file")
  if out="$(cat db/test/lib.sql "$file" | psql_su "$db" ${blok[@]+"${blok[@]}"} "$@" 2>&1)"; then
    n=0
    while IFS= read -r baris; do
      case "$baris" in
        *"NOTICE:  LULUS "*)
          n=$((n + 1))
          tandai lulus "${baris#*NOTICE:  LULUS }"
          ;;
      esac
    done <<EOF
$out
EOF
    [ -z "$RINCI" ] && echo "  $file ($db): $n pemeriksaan lulus"
    if [ "$n" -eq 0 ]; then
      tandai gagal "$file ($db): tidak ada pemeriksaan yang berjalan"
    fi
  else
    tandai gagal "$file ($db): $(cocok "$out" -E 'ERROR|GAGAL|FATAL' || printf '%s' "$out")"
  fi
}

# tolak_berkas <label> <pola galat (ERE)> <role> <database> <berkas> [opsi psql tambahan sebelum -f...]
# Berkas migrasi dijalankan psql dalam satu transaksi sebagai role; WAJIB gagal dengan pola.
tolak_berkas() {
  local label="$1" pola="$2" role="$3" db="$4" file="$5" out
  shift 5
  if out="$(psql_as "$role" "$db" -1 "$@" -f - <"$file" 2>&1)"; then
    tandai gagal "NEG penjaga $label: berkas $(basename "$file") BERHASIL dijalankan, seharusnya ditolak"
  elif cocok "$out" -Eq -- "$pola"; then
    tandai lulus "NEG penjaga $label: $(basename "$file") ditolak ($pola)"
  else
    tandai gagal "NEG penjaga $label: $(basename "$file") ditolak dengan galat tak terduga: $out"
  fi
}

# ---------------------------------------------------------------------------------------------
# 1b. Penjaga urutan terhadap basis git (review DBA F1-T14/T15 butir 3a): berkas migrasi yang
#     sudah ada di basis (git merge-base HEAD main, atau tahap-08-fase-1 bila basis main belum
#     memuat berkas migrasi) wajib identik byte demi byte di pohon kerja (tidak diubah, diganti
#     nama, atau dihapus), dan versi berkas baru wajib lebih besar dari versi tertinggi di basis.
# ---------------------------------------------------------------------------------------------
# temuan_basis <direktori basis> <direktori kini>: satu baris per temuan (kosong = bersih).
temuan_basis() {
  local basis="$1" kini="$2" f nama maks="" v
  for f in "$basis"/*.sql; do
    [ -e "$f" ] || continue
    nama="$(basename "$f")"
    v="${nama%%_*}"
    if [ -z "$maks" ] || [ "$v" \> "$maks" ]; then maks="$v"; fi
    if [ ! -e "$kini/$nama" ]; then
      echo "$nama: ada di basis tetapi hilang (dihapus/diganti nama; berkas yang sudah diterapkan tidak boleh berubah, §11.1)"
    elif ! cmp -s "$f" "$kini/$nama"; then
      echo "$nama: berbeda dari basis (berkas yang sudah diterapkan tidak boleh diubah; koreksi lewat berkas baru, §11.1)"
    fi
  done
  for f in "$kini"/*.sql; do
    [ -e "$f" ] || continue
    nama="$(basename "$f")"
    [ -e "$basis/$nama" ] && continue
    v="${nama%%_*}"
    if [ -n "$maks" ] && ! [ "$v" \> "$maks" ]; then
      echo "$nama: berkas baru dengan versi $v tidak lebih besar dari versi tertinggi di basis $maks (urutan maju saja)"
    fi
  done
}

basis_git() {
  local ref mb sistem p t n ada_ref=""
  if ! command -v git >/dev/null 2>&1 || ! git rev-parse --git-dir >/dev/null 2>&1; then
    tandai gagal "basis git: bukan repositori git atau git tidak ada (penjaga urutan butuh riwayat)"
    return 0
  fi
  BASIS=""
  BASIS_KET=""
  for ref in main tahap-08-fase-1; do
    git rev-parse -q --verify "$ref^{commit}" >/dev/null 2>&1 || continue
    mb="$(git merge-base HEAD "$ref" 2>/dev/null)" || continue
    ada_ref="$ref"
    if cocok "$(git ls-tree -r --name-only "$mb" -- db/migrations)" -q '\.sql$'; then
      BASIS="$mb"
      BASIS_KET="merge-base HEAD $ref ($(printf '%s' "$mb" | cut -c1-10))"
      break
    fi
  done
  if [ -z "$ada_ref" ]; then
    tandai gagal "basis git: ref main maupun tahap-08-fase-1 tidak ditemukan (ambil riwayat lengkap, mis. git fetch origin main:main)"
    return 0
  fi
  for sistem in app audit rme; do
    mkdir -p "$KERJA/basis/$sistem"
    if [ -n "$BASIS" ]; then
      for p in $(git ls-tree -r --name-only "$BASIS" -- "db/migrations/$sistem" | grep '\.sql$' || true); do
        git show "$BASIS:$p" >"$KERJA/basis/$sistem/$(basename "$p")"
      done
    fi
    n="$(find "$KERJA/basis/$sistem" -name '*.sql' | wc -l | tr -d ' ')"
    t="$(temuan_basis "$KERJA/basis/$sistem" "db/migrations/$sistem")"
    if [ -n "$t" ]; then
      tandai gagal "urutan terhadap basis db/migrations/$sistem: $t"
    elif [ -n "$BASIS" ]; then
      tandai lulus "urutan terhadap basis db/migrations/$sistem: $n berkas basis identik, berkas baru berversi lebih besar ($BASIS_KET)"
    else
      tandai lulus "urutan terhadap basis db/migrations/$sistem: basis (merge-base dengan main/tahap-08-fase-1) belum memuat berkas migrasi; semua berkas baru"
    fi
  done
}

basis_negatif() {
  local no=0 b k t
  kasus_basis() { # kasus_basis <label> <pola> ; berkas disiapkan di $b dan $k oleh pemanggil
    t="$(temuan_basis "$b" "$k")"
    if [ -n "$2" ]; then
      if cocok "$t" -q -- "$2"; then tandai lulus "NEG basis: $1"; else tandai gagal "NEG basis: $1 tidak terdeteksi (temuan: ${t:-kosong})"; fi
    else
      if [ -z "$t" ]; then tandai lulus "basis: $1"; else tandai gagal "basis: $1 menghasilkan temuan: $t"; fi
    fi
  }
  siapkan() {
    no=$((no + 1))
    b="$KERJA/basis-neg-$no/basis"
    k="$KERJA/basis-neg-$no/kini"
    mkdir -p "$b" "$k"
    printf 'SELECT 1;\n' >"$b/20990101000000_awal.sql"
    printf 'SELECT 2;\n' >"$b/20990102000000_kedua.sql"
    cp "$b"/*.sql "$k/"
  }
  siapkan; printf 'SELECT 3;\n' >"$k/20990103000000_ketiga.sql"
  kasus_basis "berkas basis identik + berkas baru berversi lebih besar" ""
  siapkan; printf -- '-- ubah\n' >>"$k/20990102000000_kedua.sql"
  kasus_basis "berkas yang sudah ada di basis diubah" "berbeda dari basis"
  siapkan; mv "$k/20990101000000_awal.sql" "$k/20990101000000_awal_baru.sql"
  kasus_basis "berkas basis diganti nama" "hilang (dihapus/diganti nama"
  siapkan; rm "$k/20990102000000_kedua.sql"
  kasus_basis "berkas basis dihapus" "hilang (dihapus/diganti nama"
  siapkan; printf 'SELECT 4;\n' >"$k/20990101120000_sisipan.sql"
  kasus_basis "berkas baru berversi di bawah versi tertinggi basis (sisipan)" "tidak lebih besar"
  siapkan; printf 'SELECT 5;\n' >"$k/20990102000000_kembar.sql"
  kasus_basis "berkas baru berversi sama dengan versi tertinggi basis" "tidak lebih besar"
  no=$((no + 1))
  b="$KERJA/basis-neg-$no/basis"
  k="$KERJA/basis-neg-$no/kini"
  mkdir -p "$b" "$k"
  printf 'SELECT 1;\n' >"$k/20990101000000_awal.sql"
  kasus_basis "basis tanpa berkas migrasi: semua berkas baru diterima" ""
}

echo "db-migrations-check: sqlx-cli $VERSI_AKTIF ($SQLX)"
statis
statis_negatif
basis_git
basis_negatif

IMAGE="$(sed -n 's/^[[:space:]]*image:[[:space:]]*\(postgres:[^[:space:]]*@sha256:[0-9a-f]*\)[[:space:]]*$/\1/p' infra/local/compose.yaml | sed -n '1p')"
if [ -z "$IMAGE" ]; then
  echo "image postgres (tag@digest) tidak terbaca dari infra/local/compose.yaml" >&2
  exit 1
fi
CONTAINER="rs-db-migrations-check-$$-$RANDOM"
# Port hanya di loopback; password superuser acak sekali pakai (tidak dipakai: soket trust).
# Password lewat --env-file (mode 600 di direktori kerja), tidak terlihat di daftar proses.
( umask 077 && printf 'POSTGRES_PASSWORD=sekali-pakai-%s\n' "$(acak)" >"$KERJA/pg.env" )
# Data klaster di tmpfs, bukan volume anonim di disk (KEPUTUSAN-584, sama dengan scripts/db-ephemeral.sh).
docker run -d --rm --name "$CONTAINER" -p 127.0.0.1::5432 --tmpfs /var/lib/postgresql:rw,size=2g \
  --env-file "$KERJA/pg.env" "$IMAGE" >/dev/null
rm -f "$KERJA/pg.env"
tunggu_siap
PORT="$(docker port "$CONTAINER" 5432/tcp | sed -n 's/^127\.0\.0\.1:\([0-9][0-9]*\)$/\1/p' | sed -n '1p')"
if [ -z "$PORT" ]; then
  echo "port PostgreSQL di 127.0.0.1 tidak terbaca dari docker port" >&2
  exit 1
fi
echo "  kontainer $CONTAINER ($IMAGE), 127.0.0.1:$PORT"

for f in db/roles/app.sql db/roles/audit.sql db/roles/rme.sql; do
  if out="$(psql_su postgres <"$f" 2>&1)"; then
    tandai lulus "bootstrap $f"
  else
    tandai gagal "bootstrap $f: $out"
  fi
done
if [ "$GAGAL" -ne 0 ]; then
  echo "db-migrations-check: $LULUS lulus, $GAGAL gagal (berhenti sebelum migrasi)"
  exit 1
fi

# ---------------------------------------------------------------------------------------------
# 3. Test negatif penjaga sebelum migrasi (role salah, urutan/target salah)
# ---------------------------------------------------------------------------------------------
potret >"$KERJA/potret-awal"
ROLE_TANPA_SET=""
negatif_penjaga() {
  local baris sistem db pemilik admin sp nama f app_role pertama_dir pola
  while IFS=: read -r sistem db pemilik admin sp; do
    nama="v-uji-tanpa-set-$db"
    buat_dinamis "$admin" "$db" "$nama" "$pemilik" "$sp" "$(acak)" tidak
    ROLE_TANPA_SET="$ROLE_TANPA_SET $admin:$db:$nama"
    case "$db" in
      ruang_sehat) app_role=rs_api ;;
      ruang_sehat_audit) app_role=rs_audit_writer_login ;;
      rme_audit) app_role=rme_audit_writer_login ;;
      rme) app_role=rme_api ;;
    esac
    pertama_dir="$(find "db/migrations/$sistem" -maxdepth 1 -name '*.sql' | sort | sed -n '1p')"
    for f in db/migrations/"$sistem"/*.sql; do
      [ -e "$f" ] || continue
      # Berkas audit lanjutan (F1-T21): penjaganya memanggil util.fn_audit_role, yang belum ada
      # sebelum berkas util audit diterapkan; penjaga gagal-tertutup dengan galat fungsi/skema util.
      # Penolakan "migration must run as" setelah util ada diuji di negatif_penjaga_lanjutan_audit.
      pola="migration must run as"
      if [ "$sistem" = audit ] && [ "$f" != "$pertama_dir" ]; then
        pola="migration must run as|function util\.fn_audit_role\(unknown\) does not exist|permission denied for schema util"
      fi
      tolak_berkas "$db superuser" "$pola" postgres "$db" "$f"
      tolak_berkas "$db role aplikasi $app_role" "$pola" "$app_role" "$db" "$f"
      tolak_berkas "$db role dinamis tanpa SET role (mewarisi hak pemilik)" "$pola" "$nama" "$db" "$f"
    done
  done <<EOF
$TARGET
EOF
  # Urutan/target salah pada berkas pertama tiap direktori (bootstrap F1-T13 belum lengkap,
  # database salah, pemilik sistem lain). Dijalankan dalam satu transaksi yang dibatalkan galat.
  psql_su postgres -c 'CREATE DATABASE uji_urutan' >/dev/null
  f="$(find db/migrations/app -maxdepth 1 -name '*.sql' | sort | sed -n '1p')"
  if [ -n "$f" ]; then
    tolak_berkas "urutan: app sebelum bootstrap (database tanpa skema util)" "migration order: bootstrap db/roles/app.sql" \
      postgres uji_urutan "$f" -c 'SET LOCAL ROLE rs_migration'
    tolak_berkas "urutan: app saat skema public masih ada" "migration order: bootstrap db/roles/app.sql" \
      postgres ruang_sehat "$f" -c 'CREATE SCHEMA public' -c 'SET LOCAL ROLE rs_migration'
    tolak_berkas "target: app ke database audit" "migration must run as rs_migration" \
      postgres ruang_sehat_audit "$f" -c 'SET LOCAL ROLE rs_audit_migration'
  fi
  f="$(find db/migrations/audit -maxdepth 1 -name '*.sql' | sort | sed -n '1p')"
  if [ -n "$f" ]; then
    tolak_berkas "target: audit ke database bukan audit" "migration order: db/migrations/audit must run on" \
      postgres uji_urutan "$f" -c 'SET LOCAL ROLE rs_audit_migration'
    tolak_berkas "urutan: audit saat skema util belum milik pemilik" "migration order: bootstrap db/roles/audit.sql" \
      postgres ruang_sehat_audit "$f" -c 'ALTER SCHEMA util OWNER TO postgres' -c 'SET LOCAL ROLE rs_audit_migration'
    tolak_berkas "target: pemilik audit RME ke ruang_sehat_audit" "migration must run as rs_audit_migration" \
      postgres ruang_sehat_audit "$f" -c 'SET LOCAL ROLE rme_audit_migration'
    tolak_berkas "target: pemilik audit RS ke rme_audit" "migration must run as rme_audit_migration" \
      postgres rme_audit "$f" -c 'SET LOCAL ROLE rs_audit_migration'
  fi
  psql_su postgres -c 'DROP DATABASE uji_urutan' >/dev/null
  for baris in $ROLE_TANPA_SET; do
    IFS=: read -r admin db nama <<R
$baris
R
    hapus_dinamis "$admin" "$db" "$nama"
  done
}
negatif_penjaga
potret >"$KERJA/potret-sesudah-negatif"
if diff -u "$KERJA/potret-awal" "$KERJA/potret-sesudah-negatif" >/dev/null; then
  tandai lulus "NEG penjaga: katalog (role, keanggotaan, ACL, objek) tidak berubah oleh semua percobaan yang ditolak"
else
  tandai gagal "NEG penjaga: katalog berubah: $(diff -u "$KERJA/potret-awal" "$KERJA/potret-sesudah-negatif" || true)"
fi

# ---------------------------------------------------------------------------------------------
# 4. Migrasi dengan role dinamis tiruan, dua kali
# ---------------------------------------------------------------------------------------------
DINAMIS=""
migrasi() { # migrasi <putaran> <direktori sumber pengganti opsional>
  local putaran="$1" baris sistem db pemilik admin sp nama pw out sumber
  while IFS=: read -r sistem db pemilik admin sp; do
    nama="v-mig-$db-$(acak | cut -c1-8)"
    pw="$(acak)"
    if ! out="$(buat_dinamis "$admin" "$db" "$nama" "$pemilik" "$sp" "$pw" ya 2>&1)"; then
      tandai gagal "role dinamis $nama oleh $admin: $out"
      continue
    fi
    DINAMIS="$DINAMIS $admin:$db:$nama"
    sumber="$ROOT/db/migrations/$sistem"
    # Dijalankan dari direktori kerja kosong (tanpa .env / sqlx.toml repo), URL lewat lingkungan.
    if out="$(cd "$KERJA" && DATABASE_URL="postgres://$nama:$pw@127.0.0.1:$PORT/$db?sslmode=disable" \
      "$SQLX" migrate run --no-dotenv --source "$sumber" 2>&1)"; then
      if [ "$putaran" = 2 ] && cocok "$out" -q 'Applied'; then
        tandai gagal "idempoten: sqlx migrate run putaran 2 ($db) masih menerapkan migrasi: $out"
      else
        tandai lulus "sqlx migrate run putaran $putaran: db/migrations/$sistem -> $db sebagai $nama (current_user $pemilik) ($(cocok "$out" -c 'Applied' || true) diterapkan)"
      fi
    else
      tandai gagal "sqlx migrate run putaran $putaran: db/migrations/$sistem -> $db: $out"
    fi
  done <<EOF
$TARGET
EOF
}
migrasi 1
potret >"$KERJA/potret-migrasi-1"
migrasi 2
potret >"$KERJA/potret-migrasi-2"
if diff -u "$KERJA/potret-migrasi-1" "$KERJA/potret-migrasi-2" >/dev/null; then
  tandai lulus "idempoten: katalog dan _sqlx_migrations identik setelah sqlx migrate run kedua ($(wc -l <"$KERJA/potret-migrasi-1" | tr -d ' ') baris potret)"
else
  tandai gagal "idempoten: katalog berubah pada putaran 2: $(diff -u "$KERJA/potret-migrasi-1" "$KERJA/potret-migrasi-2" || true)"
fi
if grep -q "|sqlx|" "$KERJA/potret-migrasi-1"; then
  tandai lulus "_sqlx_migrations tercatat di skema bisnis tiap database ($(grep -c '|sqlx|' "$KERJA/potret-migrasi-1" | tr -d ' ') baris)"
else
  tandai gagal "_sqlx_migrations tidak terbaca di potret"
fi

# Berkas yang sudah diterapkan lalu diubah wajib ditolak checksum sqlx (§11.1).
checksum_negatif() {
  local f n sumber="$KERJA/ubah-app" nama pw out
  f="$(find db/migrations/app -maxdepth 1 -name '*.sql' | sort | sed -n '1p')"
  [ -n "$f" ] || return 0
  mkdir -p "$sumber"
  cp db/migrations/app/*.sql "$sumber/"
  printf '%s\n' "-- perubahan setelah diterapkan" >>"$sumber/$(basename "$f")"
  nama="v-mig-ubah-$(acak | cut -c1-8)"
  pw="$(acak)"
  buat_dinamis openbao_rs_admin ruang_sehat "$nama" rs_migration app "$pw" ya >/dev/null 2>&1
  DINAMIS="$DINAMIS openbao_rs_admin:ruang_sehat:$nama"
  n="${f##*/}"
  n="${n%%_*}"
  if out="$(cd "$KERJA" && DATABASE_URL="postgres://$nama:$pw@127.0.0.1:$PORT/ruang_sehat?sslmode=disable" \
    "$SQLX" migrate run --no-dotenv --source "$sumber" 2>&1)"; then
    tandai gagal "NEG checksum: berkas migrasi yang diubah setelah diterapkan diterima sqlx"
  elif cocok "$out" -q "migration $n was previously applied but has been modified"; then
    tandai lulus "NEG checksum: berkas $n yang diubah setelah diterapkan ditolak sqlx (previously applied but has been modified)"
  else
    tandai gagal "NEG checksum: galat tak terduga: $out"
  fi
}
checksum_negatif

# Penjaga berkas audit lanjutan setelah util audit ada (F1-T21): role salah ditolak penjaga
# sebelum pernyataan lain; katalog tidak berubah. Superuser dan role dinamis tanpa "SET role"
# (mewarisi USAGE util dari pemilik) ditolak "migration must run as"; role login writer tidak punya
# USAGE skema util sehingga ditolak "permission denied for schema util" (gagal-tertutup).
negatif_penjaga_lanjutan_audit() {
  local p db pemilik admin pertama_dir f nama writer
  pertama_dir="$(find db/migrations/audit -maxdepth 1 -name '*.sql' | sort | sed -n '1p')"
  for p in ruang_sehat_audit:rs_audit_migration:openbao_rs_audit_admin:rs_audit_writer_login \
    rme_audit:rme_audit_migration:openbao_rme_audit_admin:rme_audit_writer_login; do
    IFS=: read -r db pemilik admin writer <<R
$p
R
    nama="v-uji-lanjutan-$db"
    buat_dinamis "$admin" "$db" "$nama" "$pemilik" audit "$(acak)" tidak
    for f in db/migrations/audit/*.sql; do
      [ "$f" = "$pertama_dir" ] && continue
      tolak_berkas "$db lanjutan setelah util: superuser" "migration must run as $pemilik, got postgres" postgres "$db" "$f"
      tolak_berkas "$db lanjutan setelah util: role dinamis tanpa SET role" "migration must run as $pemilik, got $nama" "$nama" "$db" "$f"
      tolak_berkas "$db lanjutan setelah util: $writer" "permission denied for schema util" "$writer" "$db" "$f"
    done
    hapus_dinamis "$admin" "$db" "$nama"
  done
}
negatif_penjaga_lanjutan_audit
potret >"$KERJA/potret-sesudah-lanjutan"
if diff -u "$KERJA/potret-migrasi-2" "$KERJA/potret-sesudah-lanjutan" >/dev/null; then
  tandai lulus "NEG penjaga lanjutan audit: katalog tidak berubah oleh percobaan yang ditolak setelah migrasi"
else
  tandai gagal "NEG penjaga lanjutan audit: katalog berubah: $(diff -u "$KERJA/potret-migrasi-2" "$KERJA/potret-sesudah-lanjutan" || true)"
fi

# ---------------------------------------------------------------------------------------------
# 5. Test katalog per database
# ---------------------------------------------------------------------------------------------
if [ "$GAGAL" -eq 0 ]; then
  jalankan_test ruang_sehat db/test/katalog.sql -v skema_harap='{app,util,ext}' -v skema_proyek='{app,util}' -v skema_mig=app -v prefiks=rs_
  jalankan_test ruang_sehat db/test/util-app.sql
  jalankan_test ruang_sehat db/test/kelas-app.sql
  for f in $TEST_TABEL_APP; do
    jalankan_test ruang_sehat "$f"
  done
  for p in rs_:ruang_sehat_audit rme_:rme_audit; do
    jalankan_test "${p#*:}" db/test/katalog.sql -v skema_harap='{audit,util,audit_detached}' \
      -v skema_proyek='{audit,util,audit_detached}' -v skema_mig=audit -v prefiks="${p%%:*}"
    jalankan_test "${p#*:}" db/test/util-audit.sql -v prefiks="${p%%:*}"
    jalankan_test "${p#*:}" db/test/kelas-audit.sql -v prefiks="${p%%:*}"
    for f in $TEST_TABEL_AUDIT; do
      jalankan_test "${p#*:}" "$f" -v prefiks="${p%%:*}"
    done
  done
  jalankan_test rme db/test/katalog.sql -v skema_harap='{app,util,ext}' -v skema_proyek='{app,util}' -v skema_mig=app -v prefiks=rme_
fi

# Penjaga urutan di dalam berkas lanjutan (review DBA butir 3b), dengan templat resmi
# db/test/templat-penjaga-lanjutan-*.sql: berkas fixture bervesi tinggi diterapkan, lalu berkas
# fixture dengan versi lebih kecil (sqlx menerapkannya tanpa menolak, SRC-399) wajib ditolak
# penjaganya. Dijalankan setelah test katalog; fixture hanya berisi penjaga dan SELECT 1.
urutan_dinamis() {
  local sistem db pemilik admin sp tmpl sumber nama pw out
  for p in app:ruang_sehat:rs_migration:openbao_rs_admin:app audit:ruang_sehat_audit:rs_audit_migration:openbao_rs_audit_admin:audit; do
    IFS=: read -r sistem db pemilik admin sp <<R
$p
R
    tmpl="db/test/templat-penjaga-lanjutan-$sistem.sql"
    sumber="$KERJA/urut-$sistem"
    mkdir -p "$sumber"
    cp db/migrations/"$sistem"/*.sql "$sumber/"
    { sed 's/@VERSI@/29991231000000/g' "$tmpl"; echo "SELECT 1;"; } >"$sumber/29991231000000_uji_urutan_tinggi.sql"
    nama="v-mig-urut-$(acak | cut -c1-8)"
    pw="$(acak)"
    buat_dinamis "$admin" "$db" "$nama" "$pemilik" "$sp" "$pw" ya >/dev/null 2>&1
    DINAMIS="$DINAMIS $admin:$db:$nama"
    if out="$(cd "$KERJA" && DATABASE_URL="postgres://$nama:$pw@127.0.0.1:$PORT/$db?sslmode=disable" \
      "$SQLX" migrate run --no-dotenv --source "$sumber" 2>&1)"; then
      tandai lulus "penjaga urutan ($db): berkas lanjutan dari templat diterima pada urutan benar"
    else
      tandai gagal "penjaga urutan ($db): berkas lanjutan dari templat ditolak padahal urutan benar: $out"
      continue
    fi
    { sed 's/@VERSI@/29991230000000/g' "$tmpl"; echo "SELECT 1;"; } >"$sumber/29991230000000_uji_urutan_mundur.sql"
    if out="$(cd "$KERJA" && DATABASE_URL="postgres://$nama:$pw@127.0.0.1:$PORT/$db?sslmode=disable" \
      "$SQLX" migrate run --no-dotenv --source "$sumber" 2>&1)"; then
      tandai gagal "NEG penjaga urutan ($db): berkas berversi lebih kecil dari migrasi terapan DITERIMA"
    elif cocok "$out" -q "migration order: version 29991230000000 is older than an applied migration"; then
      tandai lulus "NEG penjaga urutan ($db): berkas 29991230000000 setelah 29991231000000 diterapkan ditolak penjaganya"
    else
      tandai gagal "NEG penjaga urutan ($db): galat tak terduga: $out"
    fi
  done
}
if [ "$GAGAL" -eq 0 ]; then
  urutan_dinamis
fi

# revocation_statements: DROP ROLE oleh admin OpenBao berhasil hanya bila role dinamis tidak
# memiliki objek apa pun (T-04, §3.4 review N02).
for baris in $DINAMIS; do
  IFS=: read -r admin db nama <<R
$baris
R
  if out="$(hapus_dinamis "$admin" "$db" "$nama" 2>&1)"; then
    tandai lulus "T-04 revocation_statements: DROP ROLE $nama oleh $admin berhasil (tidak memiliki objek)"
  else
    tandai gagal "T-04 revocation_statements: DROP ROLE $nama gagal: $out"
  fi
done
potret >"$KERJA/potret-akhir"
if diff <(grep -E '^(role|member|database|paramacl)\|' "$KERJA/potret-awal") <(grep -E '^(role|member|database|paramacl)\|' "$KERJA/potret-akhir") >/dev/null; then
  tandai lulus "T-05 role, atribut, keanggotaan, ACL database, dan ACL parameter (pg_parameter_acl) tidak diubah migrasi; role dinamis tidak tersisa"
else
  tandai gagal "T-05 role/keanggotaan/ACL database/parameter berubah oleh migrasi: $(diff <(grep -E '^(role|member|database|paramacl)\|' "$KERJA/potret-awal") <(grep -E '^(role|member|database|paramacl)\|' "$KERJA/potret-akhir") || true)"
fi
# pg_parameter_acl (review keamanan butir Low): tidak ada role proyek dengan hak SET/ALTER SYSTEM
# atas parameter, dan potret mendeteksi GRANT SET ON PARAMETER session_replication_role.
if [ "$(psql_su postgres -At -c "SELECT count(*) FROM pg_parameter_acl p, aclexplode(p.paracl) a WHERE pg_get_userbyid(a.grantee) ~ '^(rs|rme|openbao)_'")" = 0 ]; then
  tandai lulus "T-05 pg_parameter_acl: tidak ada role proyek dengan hak atas parameter server"
else
  tandai gagal "T-05 pg_parameter_acl: ada role proyek dengan hak atas parameter server"
fi
psql_su postgres -c 'GRANT SET ON PARAMETER session_replication_role TO rs_migration' >/dev/null
potret >"$KERJA/potret-param"
psql_su postgres -c 'REVOKE SET ON PARAMETER session_replication_role FROM rs_migration' >/dev/null
if cocok "$(grep -E '^paramacl\|session_replication_role\|' "$KERJA/potret-param" || true)" -q 'rs_migration=s'; then
  tandai lulus "NEG T-05 potret mendeteksi GRANT SET ON PARAMETER session_replication_role TO rs_migration"
else
  tandai gagal "NEG T-05 GRANT SET ON PARAMETER tidak terlihat di potret: $(grep '^paramacl' "$KERJA/potret-param" || echo kosong)"
fi
if [ "$(psql_su postgres -At -c "SELECT count(*) FROM pg_roles WHERE rolname ~ '^v-'")" = 0 ]; then
  tandai lulus "pembersihan: tidak ada role dinamis tersisa"
else
  tandai gagal "pembersihan: role dinamis tersisa"
fi

echo "db-migrations-check: $LULUS lulus, $GAGAL gagal"
if [ "$GAGAL" -ne 0 ] || [ "$LULUS" -eq 0 ]; then
  exit 1
fi
