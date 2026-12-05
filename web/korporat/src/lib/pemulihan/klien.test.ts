import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { describe, expect, test } from "vitest";
import { hashSubjek } from "../server/subjek.ts";
import { buatKlienPemulihan, galatPemulihan, perluMasukUlang } from "./klien.ts";
import { KUNCI_NIAT, UMUR_NIAT_MS, simpanNiat, type PenyimpananNiat } from "./niat.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

function penyimpanan(): PenyimpananNiat & { isi: Map<string, string> } {
  const isi = new Map<string, string>();
  return {
    isi,
    getItem: (k) => isi.get(k) ?? null,
    setItem: (k, v) => {
      isi.set(k, v);
    },
    removeItem: (k) => {
      isi.delete(k);
    },
  };
}

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

function klienDengan(status: number, badan: unknown) {
  const p = penyimpanan();
  simpanNiat(p, { request_id: ID, response: "confirm", subjek: hashSubjek("s") }, Date.now());
  const permintaan: Request[] = [];
  const k = buatKlienPemulihan("csrf-uji", {
    basis: "http://127.0.0.1/bff",
    penyimpanan: p,
    fetch: (masukan) => {
      permintaan.push(masukan as Request);
      return json(status, badan);
    },
  });
  return { k, p, permintaan };
}

// trace: rancangan A32-T15 §3.3 (tabel kode), review keamanan S-07
describe("klien pemulihan akses member area", () => {
  test("jawab: POST ke BFF dengan badan {response} dan header CSRF; daftar: GET", async () => {
    const { k, permintaan } = klienDengan(200, amplop({ request_id: ID, status: "new" }));
    expect((await k.jawab(ID, "reject")).ok).toBe(true);
    const r = permintaan[0];
    expect(r?.method).toBe("POST");
    expect(r?.url).toBe(`http://127.0.0.1/bff/v1/corporate/access-recovery-requests/${ID}/peer-responses`);
    expect(r?.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(await r?.json()).toEqual({ response: "reject" });
    await k.batalkan(ID);
    expect(permintaan[1]?.url).toBe(`http://127.0.0.1/bff/v1/corporate/access-recovery-requests/${ID}/cancel`);
    await k.daftar();
    expect(permintaan[2]?.method).toBe("GET");
    expect(permintaan[2]?.url).toBe("http://127.0.0.1/bff/v1/corporate/access-recovery-requests");
  });

  test.each([
    [404, RC.tidakDitemukan, "Data tidak ditemukan."],
    [409, RC.konflikStatus, "Permintaan ini sudah selesai atau sudah Anda jawab."],
    [409, RC.pemisahanTugasPemulihan, "Anda tidak dapat menjadi saksi untuk permintaan ini."],
    [403, RC.csrfDitolak, "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi."],
    [503, "9999", "Layanan sedang tidak tersedia. Coba lagi nanti."],
  ])("status %i kode %s → pesan dari kode, bukan isi respons", async (status, kode, pesan) => {
    const { k } = klienDengan(status, amplopGalat(kode, undefined, "isi server tidak ditampilkan"));
    const h = await k.jawab(ID, "confirm");
    expect(h).toEqual({ ok: false, status, kode, pesan });
    expect(JSON.stringify(h)).not.toContain("isi server");
  });

  test("NEGATIF: 3117 tanpa rincian syarat saksi (KEPUTUSAN-948)", () => {
    const g = galatPemulihan(409, amplopGalat(RC.pemisahanTugasPemulihan, undefined, "keanggotaan dibuat sesudah permintaan"));
    expect(g.pesan).toBe("Anda tidak dapat menjadi saksi untuk permintaan ini.");
    expect(g.pesan).not.toMatch(/keanggotaan|7 hari|terbuka/);
  });

  test("galat jaringan → 503 'Layanan sedang tidak tersedia'", async () => {
    const k = buatKlienPemulihan("t", { basis: "http://127.0.0.1/bff", penyimpanan: null, fetch: () => Promise.reject(new TypeError("gagal")) });
    expect(await k.daftar()).toEqual({ ok: false, status: 503, kode: null, pesan: "Layanan sedang tidak tersedia. Coba lagi nanti." });
  });

  test("401 2008: login ulang (perluMasukUlang), niat TIDAK dihapus", async () => {
    const { k, p } = klienDengan(401, amplopGalat(RC.autentikasiUlang));
    const h = await k.jawab(ID, "confirm");
    expect(h.ok).toBe(false);
    if (h.ok) return;
    expect(perluMasukUlang(h)).toBe(true);
    expect(p.isi.has(KUNCI_NIAT)).toBe(true);
  });

  test.each([
    ["2001", RC.belumLogin],
    ["2004", RC.akunNonaktif],
    ["2007", RC.aktivasiDiproses],
    ["tanpa envelope", null],
  ])("NEGATIF S-07: 401 %s → niat dihapus, bukan login ulang", async (_n, kode) => {
    const { k, p } = klienDengan(401, kode === null ? "bukan json" : amplopGalat(kode));
    const h = await k.daftar();
    expect(h.ok).toBe(false);
    if (h.ok) return;
    expect(perluMasukUlang(h)).toBe(false);
    expect(p.isi.has(KUNCI_NIAT)).toBe(false);
  });

  test("NEGATIF: 2008 pada status selain 401 bukan login ulang", () => {
    expect(perluMasukUlang(galatPemulihan(403, amplopGalat(RC.autentikasiUlang)))).toBe(false);
  });

  test("umur niat 5 menit", () => {
    expect(UMUR_NIAT_MS).toBe(300_000);
  });
});
