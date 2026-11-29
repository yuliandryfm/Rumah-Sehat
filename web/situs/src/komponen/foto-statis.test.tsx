import { cleanup, render, screen } from "@testing-library/react";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test, vi } from "vitest";
import { fotoLokalDiizinkan } from "../konten/aturan-aman.ts";
import { FOTO, FOTO_BERANDA_LAYANAN, FOTO_LAYANAN, FOTO_REKANAN } from "../konten/foto.ts";
import { uraiLayanan } from "../konten/struktur.ts";
import type { Konten } from "../konten/tipe.ts";
import { KartuArtikel } from "./Artikel.tsx";
import { Beranda } from "./Beranda.tsx";
import { FotoStatis } from "./FotoStatis.tsx";
import { HalamanKonten } from "./HalamanKonten.tsx";
import { DetailLayanan, HalamanLayanan } from "./Layanan.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));
afterEach(cleanup);

const publik = join(dirname(fileURLToPath(import.meta.url)), "../../public");
const konten = (isi: Partial<Konten>): Konten => ({
  content_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
  content_type: "info_page",
  title: "Judul",
  body: null,
  published_at: "2026-11-20T00:00:00Z",
  ...isi,
});
const TUJUH = ["Konsultasi dokter", "Konsultasi psikolog", "Pendaftaran klinik", "Pendaftaran lab", "Home visit", "Informasi biaya MCU dan lab", "Belanja produk kesehatan"];
const MD = ["Pengantar.", ...TUJUH.flatMap((j) => ["", `## ${j}`, "", `Ringkasan ${j}.`])].join("\n");
const SEMUA = [...Object.values(FOTO_LAYANAN), ...Object.values(FOTO_BERANDA_LAYANAN), ...Object.values(FOTO), ...FOTO_REKANAN];

describe("katalog foto statis (TD-69, KEPUTUSAN-481)", () => {
  test("setiap foto: berkas ada di public/foto (WebP, di bawah 300 KB), jalur lokal sah, alt Indonesia bermakna, ukuran terisi", () => {
    for (const f of SEMUA) {
      expect(fotoLokalDiizinkan(f.src), f.src).toBe(true);
      expect(f.src).toMatch(/^\/foto\/[a-z0-9-]+\.webp$/);
      const berkas = join(publik, f.src);
      expect(existsSync(berkas), berkas).toBe(true);
      const byte = statSync(berkas).size;
      expect(byte, f.src).toBeGreaterThan(1000);
      expect(byte, f.src).toBeLessThan(300 * 1024);
      expect(f.alt.trim().length, f.src).toBeGreaterThan(15);
      expect(f.lebar, f.src).toBe(1200);
      expect(f.tinggi === 670 || f.tinggi === 896, f.src).toBe(true);
    }
  });

  test("dua belas berkas foto dipakai dan tidak ada berkas yatim", () => {
    const dipakai = new Set(SEMUA.map((f) => f.src));
    expect(dipakai.size).toBe(12);
    expect(readdirSync(join(publik, "foto")).map((n) => `/foto/${n}`).sort()).toEqual([...dipakai].sort());
  });
});

describe("FotoStatis: penjaga sumber dan alt", () => {
  test.each([
    ["host lain", { src: "//evil.test/a.webp", alt: "Alt yang cukup" }],
    ["skema", { src: "https://evil.test/a.webp", alt: "Alt yang cukup" }],
    ["alt kosong", { src: "/foto/a.webp", alt: "  " }],
    ["jalur naik", { src: "/foto/../rahasia.webp", alt: "Alt yang cukup" }],
  ])("%s tidak dirender", (_n, foto) => {
    const { container } = render(<FotoStatis foto={foto} />);
    expect(container.querySelector("img")).toBeNull();
  });

  test("hanya prioritas yang eager; selain itu lazy, dengan width dan height", () => {
    const { container } = render(
      <>
        <FotoStatis foto={FOTO.heroBeranda} prioritas />
        <FotoStatis foto={FOTO.tentangKami} />
      </>,
    );
    const [hero, lain] = [...container.querySelectorAll("img")];
    expect(hero?.getAttribute("loading")).toBe("eager");
    expect(hero?.getAttribute("fetchpriority")).toBe("high");
    expect(lain?.getAttribute("loading")).toBe("lazy");
    expect(lain?.getAttribute("fetchpriority")).toBeNull();
    for (const img of [hero, lain]) {
      expect(img?.getAttribute("width")).toBe("1200");
      expect(img?.getAttribute("height")).not.toBeNull();
    }
  });
});

describe("penempatan foto menurut desain", () => {
  test("halaman Layanan: tujuh kartu layanan bergambar sesuai ikon, belanja memakai varian Layanan", () => {
    const { container } = render(<HalamanLayanan konten={konten({ title: "Layanan", body: MD })} />);
    const src = [...container.querySelectorAll(".situs-grid-layanan img")].map((i) => i.getAttribute("src"));
    expect(src).toEqual([
      "/foto/layanan-konsultasi-dokter.webp",
      "/foto/layanan-konsultasi-psikolog.webp",
      "/foto/layanan-pendaftaran-klinik.webp",
      "/foto/layanan-pendaftaran-lab.webp",
      "/foto/layanan-home-visit.webp",
      "/foto/layanan-informasi-biaya-mcu-lab.webp",
      "/foto/layanan-belanja-produk-kesehatan-layanan.webp",
    ]);
  });

  test("Beranda: penggeser memakai varian Beranda untuk belanja; hero eager; foto korporat lazy; hanya hero yang eager", () => {
    const { container } = render(<Beranda data={{ beranda: null, layanan: konten({ body: MD }), untukPerusahaan: null, artikelTerbaru: [] }} />);
    const geser = [...container.querySelectorAll(".situs-slider__daftar img")].map((i) => i.getAttribute("src"));
    expect(geser).toHaveLength(7);
    expect(geser.at(-1)).toBe("/foto/layanan-belanja-produk-kesehatan-beranda.webp");
    const korporat = container.querySelector(".situs-korporat__foto img");
    expect(korporat?.getAttribute("src")).toBe("/foto/untuk-perusahaan-program-kesehatan-karyawan.webp");
    expect(korporat?.getAttribute("alt")).toBe("Tim karyawan perusahaan yang sehat dan produktif");
    const eager = [...container.querySelectorAll("img")].filter((i) => i.getAttribute("loading") === "eager");
    expect(eager).toHaveLength(1);
    expect(eager[0]?.getAttribute("src")).toBe("/foto/hero-beranda-konsultasi-dari-rumah.webp");
  });

  test("detail layanan memakai foto kartu; halaman isi memasang foto atas dan bawah di luar isi CMS", () => {
    const kartu = uraiLayanan(MD)?.kartu[0];
    expect(kartu).toBeDefined();
    if (kartu === undefined) return;
    const { container } = render(<DetailLayanan kartu={kartu} />);
    expect(container.querySelector(".situs-foto-lebar img")?.getAttribute("src")).toBe("/foto/layanan-konsultasi-dokter.webp");
    cleanup();
    const hal = render(<HalamanKonten konten={konten({ body: "Pembuka.\n\n## Bagian\n\nIsi." })} foto={{ atas: FOTO.korporatHero, bawah: FOTO.korporatVaksinasi }} />);
    const gambar = [...hal.container.querySelectorAll(".situs-foto-lebar img")];
    expect(gambar.map((i) => i.getAttribute("src"))).toEqual(["/foto/untuk-perusahaan-program-kesehatan-karyawan.webp", "/foto/untuk-perusahaan-vaksinasi-mcu-massal.webp"]);
    expect(gambar[0]?.getAttribute("loading")).toBe("eager");
    expect(gambar[1]?.getAttribute("loading")).toBe("lazy");
    expect(screen.getByAltText("Karyawan perusahaan mengikuti program vaksinasi dan MCU massal")).toBeDefined();
  });

  test("pengganti sementara CR-046: galeri Rekanan tanpa foto berurutan sama, alt tidak menyebut rekanan bernama; galeri tak layak dilewati", () => {
    const hal = render(<HalamanKonten konten={konten({ body: "Pembuka.\n\n## Bagian\n\nIsi." })} foto={{ atas: FOTO.rekananHero }} galeri={FOTO_REKANAN} />);
    const src = [...hal.container.querySelectorAll(".situs-foto-lebar img")].map((i) => i.getAttribute("src"));
    expect(src).toHaveLength(5);
    for (let i = 1; i < src.length; i++) expect(src[i]).not.toBe(src[i - 1]);
    expect(new Set(src).size).toBe(5);
    for (const f of [FOTO.rekananHero, FOTO.tentangKamiStaf, ...FOTO_REKANAN]) expect(f.alt).not.toMatch(/klinik (harapan|sehat bersama)|apotek sehat|PT\b/i);
    cleanup();
    const kosong = render(<HalamanKonten konten={konten({ body: "Pembuka.\n\n## Bagian\n\nIsi." })} galeri={[{ src: "https://evil.test/a.webp", alt: "Alt yang cukup" }, { src: "/foto/a.webp", alt: " " }]} />);
    expect(kosong.container.querySelector(".situs-galeri")).toBeNull();
    cleanup();
    const tentang = render(<HalamanKonten konten={konten({ body: "Pembuka.\n\n## Bagian\n\nIsi." })} foto={{ atas: FOTO.tentangKami, bawah: FOTO.tentangKamiStaf }} />);
    expect(tentang.container.querySelectorAll(".situs-foto-lebar img")).toHaveLength(2);
  });

  test("tidak ada jalur kode yang memetakan foto artikel lewat judul: gambar kartu hanya dari kolom gambar CMS", () => {
    const judul = ["Panduan memilih konsultasi online atau ke klinik", "Konsultasi online", "Tips tidur sehat"];
    for (const j of judul) {
      const { container } = render(<KartuArtikel artikel={konten({ content_type: "article", title: j })} tingkat={3} />);
      expect(container.querySelector("img"), j).toBeNull();
      cleanup();
    }
    const url = "/v1/public/content/images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
    const cms = render(<KartuArtikel artikel={konten({ content_type: "article", title: "Tips tidur sehat", image: { url, alt_text: "Gambar CMS" } })} tingkat={3} />);
    const img = cms.container.querySelector(".situs-artikel__foto img");
    expect(img?.getAttribute("src")).toBe(url);
    expect(img?.getAttribute("alt")).toBe("Gambar CMS");
    expect(img?.getAttribute("loading")).toBe("lazy");
    cleanup();
    // Gambar CMS tanpa alt atau dari luar jalur publik tidak dirender.
    for (const image of [{ url, alt_text: " " }, { url: "https://evil.test/a.png", alt_text: "x" }]) {
      const r = render(<KartuArtikel artikel={konten({ content_type: "article", title: "x", image })} tingkat={3} />);
      expect(r.container.querySelector("img")).toBeNull();
      cleanup();
    }
    // Penjaga sumber: katalog foto tidak punya slot artikel dan Artikel.tsx tidak mengimpor katalog foto statis.
    const sumber = (rel: string) => readFileSync(join(dirname(fileURLToPath(import.meta.url)), rel), "utf8");
    expect(Object.keys(FOTO).some((k) => /artikel/i.test(k))).toBe(false);
    expect(sumber("../konten/foto.ts")).not.toMatch(/fotoArtikel|artikel-panduan/);
    expect(sumber("./Artikel.tsx")).not.toMatch(/konten\/foto|FotoStatis/);
    expect(existsSync(join(publik, "foto", "artikel-panduan-konsultasi-online.webp"))).toBe(false);
  });
});
