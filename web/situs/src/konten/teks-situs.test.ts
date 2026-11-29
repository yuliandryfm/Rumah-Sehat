import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test, vi } from "vitest";
import { buatKlienKontenApi } from "./api.ts";
import { KlienKontenContoh } from "./contoh.ts";
import { KontenTidakTersedia } from "./index.ts";
import { selesaikanTeks, TEKS_BAWAAN } from "./teks-situs.ts";
import { teksDariKlien } from "./teks-situs-server.ts";
import type { KlienKonten, TeksSitusApi } from "./tipe.ts";

const sini = dirname(fileURLToPath(import.meta.url));

const SLOT = (slot: TeksSitusApi["slot"], fields: Record<string, string>): TeksSitusApi => ({ slot, fields });
const BAND = (slot: TeksSitusApi["slot"], title = "Judul CMS", text = "Teks CMS"): TeksSitusApi => SLOT(slot, { title, text });
const TAB = { all: "Semua CMS", all_services: "Semua layanan CMS", consultation: "Konsultasi CMS", clinic_lab: "Klinik CMS", home_shopping: "Home CMS" };

describe("teks bawaan (CR-043)", () => {
  test("sama persis dengan data awal migrasi (teks mockup yang disetujui user, KEPUTUSAN-494)", () => {
    const sql = readFileSync(join(sini, "../../../../db/migrations/app/20261128600000_content_cms_site_text.sql"), "utf8");
    const b = TEKS_BAWAAN;
    const semua = [
      ...b.kartuHero.flatMap((k) => [k.label, k.isi]),
      ...[b.band.bawaan, ...Object.values(b.band.halaman), b.bannerKeamanan].flatMap((t) => [t.judul, t.isi]),
      b.tab.semua,
      b.tab.semuaLayanan,
      ...Object.values(b.tab.kategori),
    ];
    expect(semua.length).toBe(4 + 8 + 2 + 5);
    for (const teks of semua) expect(sql, teks).toContain(`'${teks}'`);
  });

  test("tanpa teks dari CMS: hasil = bawaan", () => {
    expect(selesaikanTeks([])).toEqual(TEKS_BAWAAN);
  });
});

describe("selesaikanTeks", () => {
  test("slot dari CMS menggantikan bawaan slot itu saja; teks dipangkas", () => {
    const t = selesaikanTeks([
      SLOT("hero_cards", { card1_label: " A ", card1_value: "B", card2_label: "C", card2_value: "D" }),
      BAND("download_band_contact", "Judul kontak", "Teks kontak"),
      SLOT("service_tabs", TAB),
    ]);
    expect(t.kartuHero).toEqual([
      { label: "A", isi: "B" },
      { label: "C", isi: "D" },
    ]);
    expect(t.band.halaman["/kontak"]).toEqual({ judul: "Judul kontak", isi: "Teks kontak" });
    expect(t.band.halaman["/layanan"]).toEqual(TEKS_BAWAAN.band.halaman["/layanan"]);
    expect(t.band.bawaan).toEqual(TEKS_BAWAAN.band.bawaan);
    expect(t.bannerKeamanan).toEqual(TEKS_BAWAAN.bannerKeamanan);
    expect(t.tab).toEqual({ semua: "Semua CMS", semuaLayanan: "Semua layanan CMS", kategori: { konsultasi: "Konsultasi CMS", "klinik-lab": "Klinik CMS", "home-belanja": "Home CMS" } });
  });

  test.each([
    ["terlalu panjang", BAND("security_banner", "x".repeat(121))],
    ["isian kurang", SLOT("security_banner", { title: "saja" })],
    ["isian kosong", BAND("security_banner", "   ")],
    ["karakter kendali", BAND("security_banner", "baris\nbaru")],
    ["tab", BAND("security_banner", "a\tb")],
    ["lebar nol", BAND("security_banner", "a​b")],
    ["pembalik arah", BAND("security_banner", "a‮b")],
    ["spasi non-pecah", BAND("security_banner", "a b")],
    ["tanda HTML", BAND("security_banner", "<b>x</b>")],
  ])("slot tidak sah (%s) kembali ke bawaan slot itu seluruhnya", (_nama, item) => {
    expect(selesaikanTeks([item]).bannerKeamanan).toEqual(TEKS_BAWAAN.bannerKeamanan);
  });

  test("slot tidak dikenal dan bentuk salah diabaikan; versi pertama per slot dipakai", () => {
    const aneh = [{ slot: "tidak_ada", fields: { a: "b" } }, { slot: "security_banner", fields: null }, BAND("security_banner", "Pertama"), BAND("security_banner", "Kedua")] as unknown as TeksSitusApi[];
    expect(selesaikanTeks(aneh).bannerKeamanan.judul).toBe("Pertama");
  });

  test("isian yang melebihi batas karakter diukur per karakter, bukan per byte", () => {
    expect(selesaikanTeks([BAND("security_banner", "é".repeat(120))]).bannerKeamanan.judul).toBe("é".repeat(120));
  });
});

describe("teksDariKlien: tidak pernah kosong atau galat", () => {
  const klien = (teksSitus: () => Promise<TeksSitusApi[]>): KlienKonten => {
    const dasar = new KlienKontenContoh();
    return { ambilHalaman: (h) => dasar.ambilHalaman(h), ambilItem: () => dasar.ambilItem(), daftar: () => dasar.daftar(), teksSitus };
  };

  test("backend galat atau tidak terjangkau → teks bawaan", async () => {
    expect(await teksDariKlien(klien(() => Promise.reject(new KontenTidakTersedia("mati"))))).toEqual(TEKS_BAWAAN);
  });

  test("konten CMS hilang (daftar kosong, sumber contoh) → teks bawaan", async () => {
    expect(await teksDariKlien(new KlienKontenContoh())).toEqual(TEKS_BAWAAN);
  });

  test("teks tayang dari klien dipakai", async () => {
    const t = await teksDariKlien(klien(() => Promise.resolve([BAND("security_banner", "Dari CMS")])));
    expect(t.bannerKeamanan.judul).toBe("Dari CMS");
  });
});

describe("klien API: teks situs", () => {
  const respons = (status: number, badan: unknown) => new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } });

  test("memanggil /v1/public/content/site-texts tanpa kredensial dan mengembalikan daftar slot", async () => {
    const fetchTiruan = vi.fn<typeof fetch>(() => Promise.resolve(respons(200, { response_code: "2000000", response_description: "Berhasil", data: [BAND("security_banner")] })));
    const hasil = await buatKlienKontenApi("http://api.test", fetchTiruan).teksSitus();
    expect(hasil).toEqual([BAND("security_banner")]);
    const req = fetchTiruan.mock.calls[0]?.[0] as Request | undefined;
    expect(req?.url).toBe("http://api.test/v1/public/content/site-texts");
    expect(req?.credentials).toBe("omit");
    expect(req?.headers.get("cookie")).toBeNull();
  });

  test("galat 500, 429, jaringan, dan bentuk salah → KontenTidakTersedia (pemanggil memakai bawaan)", async () => {
    for (const f of [() => Promise.resolve(respons(500, {})), () => Promise.resolve(respons(429, {})), () => Promise.reject(new Error("putus")), () => Promise.resolve(respons(200, { data: "bukan daftar" }))]) {
      await expect(buatKlienKontenApi("http://api.test", vi.fn<typeof fetch>(f)).teksSitus()).rejects.toBeInstanceOf(KontenTidakTersedia);
    }
  });
});
