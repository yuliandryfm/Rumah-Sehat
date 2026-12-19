import { describe, expect, test } from "vitest";
import { HEADER_STATIS, buatCsp, buatNonce } from "../keamanan.ts";
import { idKorelasi, kodeReferensi } from "./korelasi.ts";
import { ITEM_NAV, SUB_PERAN, menuUntuk, type ItemNav } from "./navigasi.ts";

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

describe("navigasi menurut sub-peran", () => {
  const daftar: readonly ItemNav[] = [
    { href: "/", label: "Beranda", untuk: "semua" },
    { href: "/a", label: "Hanya Verifikator", untuk: ["Verifikator"] },
    { href: "/b", label: "Keuangan atau Auditor", untuk: ["Keuangan", "Auditor"] },
  ];

  test("tujuh sub-peran admin (PRD §3.1)", () => {
    expect(SUB_PERAN).toHaveLength(7);
  });

  test("setiap sub-peran hanya melihat menunya; tanpa sub-peran dikenal hanya menu untuk semua", () => {
    expect(menuUntuk(["Verifikator"], daftar).map((i) => i.href)).toEqual(["/", "/a"]);
    expect(menuUntuk(["Auditor"], daftar).map((i) => i.href)).toEqual(["/", "/b"]);
    expect(menuUntuk(["Verifikator", "Keuangan"], daftar).map((i) => i.href)).toEqual(["/", "/a", "/b"]);
    expect(menuUntuk([], daftar).map((i) => i.href)).toEqual(["/"]);
    expect(menuUntuk(["Peran Karangan"], daftar).map((i) => i.href)).toEqual(["/"]);
  });

  test("daftar menu bawaan hanya memuat tautan ke halaman yang ada (Beranda, Konten F1-T95, Verifikasi F1-T64, Audit log US-1502, Keluhan pasien US-1104, Pemulihan akses HR A32-T15, Hak subjek data US-1603, Invoice korporat CR-047 Paket 5b, Mutasi bank dan Persetujuan Keuangan US-1910, Keuangan rekanan dan Pengaturan pajak CR-057 Paket 1, Kelola admin US-208)", () => {
    expect(ITEM_NAV.map((i) => i.href)).toEqual(["/", "/konten", "/verifikasi", "/verifikasi-perusahaan", "/perusahaan", "/perubahan-data-perusahaan", "/audit-log", "/keluhan", "/pesanan-korporat", "/pemulihan-akses", "/hak-subjek", "/invoice-korporat", "/mutasi-bank", "/penyelesaian-kasus", "/penutupan-pesanan", "/persetujuan-keuangan", "/rekonsiliasi-pembayaran", "/pendaftaran-rekanan", "/verifikasi-nakes", "/rekanan-keuangan", "/pengaturan-pajak", "/biaya-pembayaran", "/layanan-master", "/rekanan-layanan", "/akun-pasien", "/kelola-admin", "/parameter-bisnis"]);
    // US-1603: hanya Petugas PDP yang memproses permintaan hak subjek data; Super Admin tidak otomatis.
    expect(menuUntuk(["Petugas PDP"]).map((i) => i.href)).toEqual(["/", "/hak-subjek"]);
    expect(menuUntuk(["Layanan Pelanggan"]).map((i) => i.href)).toEqual(["/", "/keluhan", "/pesanan-korporat", "/pemulihan-akses", "/akun-pasien"]);
    expect(menuUntuk(["Keuangan"]).map((i) => i.href)).toEqual(["/", "/invoice-korporat", "/mutasi-bank", "/penyelesaian-kasus", "/penutupan-pesanan", "/persetujuan-keuangan", "/rekonsiliasi-pembayaran", "/rekanan-keuangan", "/pengaturan-pajak", "/biaya-pembayaran", "/layanan-master"]);
    // CR-057 Paket 1: Verifikator memutuskan rekening settlement di Keuangan rekanan.
    expect(menuUntuk(["Verifikator"]).map((i) => i.href)).toEqual(["/", "/verifikasi", "/verifikasi-perusahaan", "/perusahaan", "/perubahan-data-perusahaan", "/pemulihan-akses", "/pendaftaran-rekanan", "/verifikasi-nakes", "/rekanan-keuangan"]);
    // Super Admin dapat menjadi orang kedua (KEPUTUSAN-1540) tetapi tidak mencatat mutasi.
    // TD-758: Layanan dan harga rekanan hanya Super Admin (KEPUTUSAN-578), tidak untuk Verifikator atau Keuangan.
    expect(menuUntuk(["Super Admin"]).map((i) => i.href)).toEqual(["/", "/audit-log", "/persetujuan-keuangan", "/layanan-master", "/rekanan-layanan", "/akun-pasien", "/kelola-admin", "/parameter-bisnis"]);
  });
});
