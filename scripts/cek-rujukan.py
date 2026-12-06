#!/usr/bin/env python3
"""Cek rujukan register (pengganti butir 3 fact-checker per paket, keputusan user 2026-12-05).

Pemakaian: python3 -I scripts/cek-rujukan.py <basis> [<ujung>]
Mengambil baris yang DITAMBAHKAN di `git diff <basis> <ujung>` (default ujung: pohon kerja + index),
mencari rujukan KEPUTUSAN-n, ASUMSI-n, SRC-n, TD-n, lalu memastikan setiap nomor terdaftar sebagai baris
tabel di register pada ujung: decision-log.md (KEPUTUSAN, ASUMSI), sources.md (SRC), backlog.md (TD).
Nomor ditulis dengan/atau tanpa nol di depan (SRC-01 = SRC-1). Kode keluar 1 bila ada yang tidak terdaftar.
"""
import re
import subprocess
import sys

REGISTER = {
    "KEPUTUSAN": "docs/decision-log.md",
    "ASUMSI": "docs/decision-log.md",
    "SRC": "docs/sources.md",
    "TD": "docs/backlog.md",
}
POLA_RUJUKAN = re.compile(r"\b(KEPUTUSAN|ASUMSI|SRC|TD)-(\d+)\b")


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def isi_register(path: str, ujung: str | None) -> str:
    return git("show", f"{ujung}:{path}") if ujung else open(path, encoding="utf-8").read()


def main() -> int:
    if len(sys.argv) not in (2, 3):
        print(__doc__)
        return 2
    basis = sys.argv[1]
    ujung = sys.argv[2] if len(sys.argv) == 3 else None
    diff = git("diff", "-U0", basis, *( [ujung] if ujung else [] ))
    dirujuk: dict[tuple[str, int], str] = {}
    berkas = ""
    for baris in diff.splitlines():
        if baris.startswith("+++ "):
            berkas = baris[6:] if baris.startswith("+++ b/") else baris[4:]
        elif baris.startswith("+") and not baris.startswith("+++"):
            for jenis, angka in POLA_RUJUKAN.findall(baris):
                dirujuk.setdefault((jenis, int(angka)), berkas)
    terdaftar: set[tuple[str, int]] = set()
    for jenis, path in REGISTER.items():
        pola = re.compile(rf"^\|\s*{jenis}-(\d+)\s*\|", re.M)
        terdaftar |= {(jenis, int(n)) for n in pola.findall(isi_register(path, ujung))}
    hilang = sorted(k for k in dirujuk if k not in terdaftar)
    for jenis, angka in hilang:
        print(f"TIDAK TERDAFTAR  {jenis}-{angka}  (dirujuk di {dirujuk[(jenis, angka)]}; register {REGISTER[jenis]})")
    print(f"cek-rujukan: {len(dirujuk)} rujukan di baris baru, {len(hilang)} tidak terdaftar")
    return 1 if hilang else 0


if __name__ == "__main__":
    sys.exit(main())
