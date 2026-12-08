import { describe, expect, test } from "vitest";
import { HEADER_DINAMIS, HEADER_STATIS, buatCsp, buatNonce } from "../keamanan.ts";
import { idKorelasi, kodeReferensi } from "./korelasi.ts";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { MENU, jejakHalaman } from "./navigasi.ts";

describe("CSP dan header keamanan", () => {
  test("CSP bernonce: tanpa unsafe-*, tanpa host pihak ketiga, tanpa sematan", () => {
    const csp = buatCsp("abc123");
    expect(csp).toContain("script-src 'self' 'nonce-abc123' 'strict-dynamic'");
    expect(csp).toContain("style-src 'self' 'nonce-abc123'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("object-src 'none'");
    expect(csp).toContain("connect-src 'self'");
    expect(csp).not.toMatch(/unsafe-/);
    expect(csp).not.toMatch(/https?:\/\//);
  });

  test("unsafe-eval hanya saat mode development", () => {
    expect(buatCsp("n", true)).toContain("'unsafe-eval'");
    expect(buatCsp("n", false)).not.toContain("unsafe-eval");
  });

  test("CSP berkas statis tanpa nonce", () => {
    expect(buatCsp(null)).not.toContain("nonce-");
  });

  test("nonce acak per panggilan, header statis lengkap", () => {
    expect(buatNonce()).not.toBe(buatNonce());
    const nama = HEADER_STATIS.map((h) => h.key);
    for (const wajib of ["Strict-Transport-Security", "X-Content-Type-Options", "Referrer-Policy", "Permissions-Policy", "X-Frame-Options"]) {
      expect(nama).toContain(wajib);
    }
  });
});

describe("ID korelasi dan kode referensi (KEPUTUSAN-172)", () => {
  const uuid = "0193a5e6-7f00-7abc-8def-0123456789ab";

  test("UUID sah dipakai ulang (huruf kecil); selain itu UUID baru", () => {
    expect(idKorelasi(uuid.toUpperCase())).toBe(uuid);
    expect(idKorelasi("bukan-uuid")).toMatch(/^[0-9a-f-]{36}$/);
    expect(idKorelasi("bukan-uuid")).not.toBe("bukan-uuid");
    expect(idKorelasi(null)).toMatch(/^[0-9a-f-]{36}$/);
  });

  test("correlation_id didahulukan dari digest", () => {
    expect(kodeReferensi({ correlationId: uuid, digest: "1234567890" })).toBe(uuid);
    expect(kodeReferensi({ digest: "1234567890" })).toBe("1234567890");
  });

  test("nilai tidak sah ditolak: teks galat, markup, terlalu panjang atau pendek → null", () => {
    expect(kodeReferensi({})).toBeNull();
    expect(kodeReferensi({ digest: "<script>alert(1)</script>" })).toBeNull();
    expect(kodeReferensi({ digest: "Error: kueri gagal pada tabel patients" })).toBeNull();
    expect(kodeReferensi({ digest: "a".repeat(65) })).toBeNull();
    expect(kodeReferensi({ digest: "abc" })).toBeNull();
    expect(kodeReferensi({ correlationId: 42 })).toBeNull();
  });
});

describe("navigasi member area (K01 layar 9)", () => {
  test("lima menu (CR-039) + Profil perusahaan (CR-054); semua menu punya halaman (Peserta aktif sejak CR-051 P2)", () => {
    expect(MENU.map((i) => i.label)).toEqual(["Beranda", "Pesanan", "Peserta", "Tagihan", "Tim HR", "Profil perusahaan"]);
    expect(MENU.map((i) => i.href)).toEqual(["/", "/pesanan", "/peserta", "/tagihan", "/kelola-hr", "/profil-perusahaan"]);
    expect(MENU.filter((i) => i.href === undefined)).toEqual([]);
  });

  test("negatif: setiap tautan menu menunjuk rute yang punya berkas halaman", () => {
    const akar = fileURLToPath(new URL("../app/(terautentikasi)", import.meta.url));
    for (const i of MENU) {
      if (i.href === undefined) continue;
      const berkas = join(akar, i.href === "/" ? "" : i.href, "page.tsx");
      expect(existsSync(berkas), `${i.label} -> ${i.href}`).toBe(true);
    }
    // Rute yang bukan menu tidak punya halaman: tautan ke sana akan menjadi 404.
    for (const rute of ["invoice"]) {
      expect(existsSync(join(akar, rute, "page.tsx"))).toBe(false);
    }
  });
});

describe("header respons dinamis", () => {
  test("no-store untuk respons dinamis (data peserta); berkas statis tidak ikut", () => {
    expect(HEADER_DINAMIS).toEqual([{ key: "Cache-Control", value: "no-store" }]);
    expect(HEADER_STATIS.map((h) => h.key)).not.toContain("Cache-Control");
  });
});


describe("jejak halaman (kepala member area, mockup 2026-12-07)", () => {
  const label = (j: string) => jejakHalaman(j).map((b) => (b.href === undefined ? b.label : `${b.label}>${b.href}`));
  test("halaman menu dan turunannya; butir terakhir tanpa tautan", () => {
    expect(label("/")).toEqual(["Beranda"]);
    expect(label("/verifikasi")).toEqual(["Beranda>/", "Status verifikasi"]);
    expect(label("/pesanan")).toEqual(["Pesanan"]);
    expect(label("/katalog")).toEqual(["Pesanan>/pesanan", "Katalog layanan"]);
    expect(label("/pesanan/baru")).toEqual(["Pesanan>/pesanan", "Buat pesanan"]);
    expect(label("/pesanan/0190/peserta")).toEqual(["Pesanan>/pesanan", "Peserta pesanan"]);
    expect(label("/pesanan/0193a5e6-7f00-7abc-8def-0123456789ab")).toEqual(["Pesanan>/pesanan", "Detail pesanan"]);
    expect(label("/pesanan/0193a5e6-7f00-7abc-8def-0123456789ab/dibuat")).toEqual(["Pesanan>/pesanan", "Pesanan dibuat"]);
    expect(label("/peserta")).toEqual(["Peserta"]);
    expect(label("/peserta/tambah")).toEqual(["Peserta>/peserta", "Tambah peserta"]);
    expect(label("/peserta/impor")).toEqual(["Peserta>/peserta", "Impor peserta"]);
    expect(label("/peserta/0193a5e6-7f00-7abc-8def-0123456789ab")).toEqual(["Peserta>/peserta", "Detail peserta"]);
    expect(label("/peserta/grup")).toEqual(["Peserta>/peserta", "Grup"]);
    expect(label("/peserta/grup/0193a5e6-7f00-7abc-8def-0123456789ab")).toEqual(["Peserta>/peserta", "Grup>/peserta/grup", "Detail grup"]);
    expect(label("/tagihan")).toEqual(["Tagihan"]);
    expect(label("/tagihan/IV-261206-7K3M9Q")).toEqual(["Tagihan>/tagihan", "Detail invoice"]);
    expect(label("/kelola-hr")).toEqual(["Tim HR"]);
    expect(label("/kelola-hr/pemulihan-akses")).toEqual(["Tim HR>/kelola-hr", "Permintaan pemulihan rekan"]);
    expect(label("/profil-perusahaan")).toEqual(["Profil perusahaan"]);
  });

  test("negatif: jalur tak dikenal atau terlalu dalam → kosong (tidak menebak); ID tidak pernah menjadi label", () => {
    for (const j of ["/peserta/a/b", "/pesanan/a/b/c", "/tagihan/a/b", "/kelola-hr/lain", "/verifikasi/x", "/katalog/x", "/profil-perusahaan/ubah"]) {
      expect(jejakHalaman(j), j).toEqual([]);
    }
    expect(jejakHalaman("/pesanan/rahasia-123").some((b) => b.label.includes("rahasia"))).toBe(false);
  });

  test("setiap tautan jejak menuju rute menu atau katalog yang ada", () => {
    const rute = new Set(["/", "/pesanan", "/katalog", "/tagihan", "/kelola-hr"]);
    for (const j of ["/verifikasi", "/katalog", "/pesanan/baru", "/pesanan/x", "/pesanan/x/dibuat", "/tagihan/x", "/kelola-hr/pemulihan-akses"]) {
      for (const b of jejakHalaman(j)) if (b.href !== undefined) expect(rute.has(b.href), `${j} ${b.href}`).toBe(true);
    }
  });
});
