// CR-058: rute promo situs. Klien konten ditiru supaya jenis konten, saringan, dan kursor yang diminta dapat
// diperiksa; data uji sintetis saja.
import { afterEach, describe, expect, test, vi } from "vitest";
import type { HasilDaftar, KlienKonten, Konten, OpsiDaftar } from "../konten/tipe.ts";

const tidakDitemukan = vi.hoisted(() => new Error("NEXT_NOT_FOUND"));
vi.mock("next/navigation", () => ({
  notFound: () => {
    throw tidakDitemukan;
  },
}));

const klien = vi.hoisted(() => {
  const keadaan: { item: Konten | null; daftarDiminta: (OpsiDaftar | undefined)[]; itemDiminta: string[] } = { item: null, daftarDiminta: [], itemDiminta: [] };
  return keadaan;
});
vi.mock("../konten/index.ts", () => ({
  ambilKlienKonten: (): KlienKonten => ({
    ambilHalaman: () => Promise.resolve(null),
    ambilItem: (id: string) => {
      klien.itemDiminta.push(id);
      return Promise.resolve(klien.item);
    },
    daftar: (opsi?: OpsiDaftar): Promise<HasilDaftar> => {
      klien.daftarDiminta.push(opsi);
      return Promise.resolve({ item: [], kursorBerikut: null });
    },
    teksSitus: () => Promise.resolve([]),
  }),
}));
vi.mock("../konten/teks-situs-server.ts", () => ({ ambilTeksSitus: () => Promise.resolve(undefined) }));

import HalamanDetailPromo from "./promo/[id]/page.tsx";
import HalamanPromo from "./promo/page.tsx";
import HalamanBeranda from "./page.tsx";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PROMO: Konten = { content_id: ID, content_type: "promo", title: "Promo sintetis", body: "Isi", published_at: "2026-12-01T00:00:00Z", site_page: "home" };

afterEach(() => {
  klien.item = null;
  klien.daftarDiminta = [];
  klien.itemDiminta = [];
});

describe("detail promo /promo/[id]", () => {
  test("ID bukan UUID → tidak ditemukan tanpa memanggil backend", async () => {
    for (const id of ["bukan-uuid", "../../etc/passwd", `${ID}x`]) {
      await expect(HalamanDetailPromo({ params: Promise.resolve({ id }) })).rejects.toBe(tidakDitemukan);
    }
    expect(klien.itemDiminta).toEqual([]);
  });

  test("tidak tayang (404 backend: draf, terjadwal, berakhir, diarsipkan, terhapus, kanal aplikasi) → tidak ditemukan", async () => {
    klien.item = null;
    await expect(HalamanDetailPromo({ params: Promise.resolve({ id: ID }) })).rejects.toBe(tidakDitemukan);
  });

  test.each(["article", "info_page", "banner"] as const)("konten tayang berjenis %s bukan promo → tidak ditemukan", async (jenis) => {
    klien.item = { ...PROMO, content_type: jenis };
    await expect(HalamanDetailPromo({ params: Promise.resolve({ id: ID }) })).rejects.toBe(tidakDitemukan);
  });

  test("promo tayang → dirender", async () => {
    klien.item = PROMO;
    const el = await HalamanDetailPromo({ params: Promise.resolve({ id: ID }) });
    expect(el.props).toMatchObject({ promo: PROMO });
    expect(klien.itemDiminta).toEqual([ID]);
  });
});

describe("daftar promo /promo dan Beranda", () => {
  test("daftar meminta jenis promo saja; kursor UUID diteruskan, selain UUID diabaikan", async () => {
    await HalamanPromo({ searchParams: Promise.resolve({ kursor: ID }) });
    await HalamanPromo({ searchParams: Promise.resolve({ kursor: "'; drop table" }) });
    await HalamanPromo({ searchParams: Promise.resolve({ kursor: [ID, ID] }) });
    expect(klien.daftarDiminta).toEqual([
      { jenis: "promo", batas: 12, kursor: ID },
      { jenis: "promo", batas: 12 },
      { jenis: "promo", batas: 12 },
    ]);
  });

  test("Beranda meminta paling banyak tiga promo selain artikel", async () => {
    await HalamanBeranda();
    expect(klien.daftarDiminta).toContainEqual({ jenis: "promo", batas: 3 });
    expect(klien.daftarDiminta).toContainEqual({ jenis: "article", batas: 3 });
  });
});
