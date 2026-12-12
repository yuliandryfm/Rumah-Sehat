// CR-058 (KEPUTUSAN-1702 opsi A): tempat tayang promo kanal situs. Data uji sintetis saja.
import { cleanup, render, screen, within } from "@testing-library/react";
import { gambarDiizinkan, tautanDiizinkan } from "@rs/konten-aman";
import { PAYLOAD_GAMBAR, PAYLOAD_HTML, PAYLOAD_TAUTAN } from "@rs/konten-aman/uji";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Konten } from "../konten/tipe.ts";
import { NAV_PROMO, NAV_UTAMA, SEMBILAN_HALAMAN } from "../navigasi.ts";
import { Beranda, type DataBeranda } from "./Beranda.tsx";
import { KerangkaSitus } from "./KerangkaSitus.tsx";
import { BagianPromoBeranda, CATATAN_PROMO, DaftarPromo, DetailPromo, KartuPromo, teksBerlakuSampai } from "./Promo.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));

afterEach(() => {
  cleanup();
  jalur.nilai = "/";
});

const IMG = "/v1/public/content/images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const id = (n: number) => `0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a${String(10 + n)}`;
function promo(n: number, lain: Partial<Konten> = {}): Konten {
  return {
    content_id: id(n),
    content_type: "promo",
    title: `Promo sintetis ${String(n)}`,
    body: "Informasi promo **sintetis** untuk uji.",
    published_at: "2026-12-01T03:00:00Z",
    site_page: "home",
    ...lain,
  };
}
const KOSONG: DataBeranda = { beranda: null, layanan: null, untukPerusahaan: null, artikelTerbaru: [] };

/** Pola harga, potongan, atau voucher yang tidak boleh dibuat situs sendiri (US-1802 AC3). */
const POLA_HARGA = /Rp\s?\d|\d+\s?%|diskon|potongan harga|voucher|kode promo|harga coret/i;

describe("Beranda: bagian Promo (CR-058 butir 1)", () => {
  test("tanpa promo tayang → bagian tidak dirender sama sekali", () => {
    for (const data of [KOSONG, { ...KOSONG, promoTerbaru: [] }]) {
      const { container } = render(<Beranda data={data} />);
      expect(screen.queryByRole("heading", { name: "Promo yang sedang berlangsung" })).toBeNull();
      expect(container.querySelector(".situs-grid-promo")).toBeNull();
      expect(screen.queryByRole("link", { name: /Lihat semua promo/ })).toBeNull();
      cleanup();
    }
  });

  test("paling banyak tiga kartu, urutan dari backend (terbaru dulu), tautan ke detail dan ke /promo", () => {
    render(<Beranda data={{ ...KOSONG, promoTerbaru: [promo(1), promo(2), promo(3), promo(4)] }} />);
    const bagian = screen.getByRole("region", { name: "Promo yang sedang berlangsung" });
    const judul = within(bagian).getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(judul).toEqual(["Promo sintetis 1", "Promo sintetis 2", "Promo sintetis 3"]);
    expect(within(bagian).getByRole("link", { name: "Promo sintetis 1" }).getAttribute("href")).toBe(`/promo/${id(1)}`);
    expect(within(bagian).getByRole("link", { name: /Lihat semua promo/ }).getAttribute("href")).toBe("/promo");
  });

  test("bagian Promo terletak setelah Layanan dan sebelum Untuk Perusahaan", () => {
    const { container } = render(<Beranda data={{ ...KOSONG, promoTerbaru: [promo(1)] }} />);
    const urutan = [...container.querySelectorAll("section h2")].map((h) => h.id);
    expect(urutan.indexOf("b-promo")).toBe(urutan.indexOf("b-layanan") + 1);
    expect(urutan.indexOf("b-korporat")).toBe(urutan.indexOf("b-promo") + 1);
  });

  test("konten bukan promo yang terselip di data tidak dirender sebagai promo", () => {
    render(<BagianPromoBeranda promo={[promo(1, { content_type: "article", title: "Artikel nyasar" })]} />);
    expect(screen.queryByText("Artikel nyasar")).toBeNull();
    expect(screen.queryByRole("region")).toBeNull();
  });
});

describe("Kartu promo", () => {
  test("gambar hanya dari endpoint gambar publik dengan teks alternatif; selain itu panel ikon dekoratif", () => {
    const { container: bergambar } = render(
      <ul>
        <KartuPromo promo={promo(1, { image: { url: IMG, alt_text: "Ilustrasi promo sintetis" } })} tingkat={3} />
      </ul>,
    );
    const img = bergambar.querySelector("img");
    expect(img?.getAttribute("src")).toBe(IMG);
    expect(img?.getAttribute("alt")).toBe("Ilustrasi promo sintetis");
    cleanup();
    for (const image of [
      { url: "https://contoh.invalid/x.png", alt_text: "Luar" },
      { url: "javascript:alert(1)", alt_text: "Skrip" },
      { url: IMG, alt_text: "  " },
    ]) {
      const { container } = render(
        <ul>
          <KartuPromo promo={promo(2, { image })} tingkat={3} />
        </ul>,
      );
      expect(container.querySelector("img")).toBeNull();
      expect(container.querySelector(".situs-promo__hias")?.getAttribute("aria-hidden")).toBe("true");
      cleanup();
    }
  });

  test("kategori CMS (bila ada) dan tanggal tayang WIB; tanpa harga, potongan, atau voucher", () => {
    const { container } = render(
      <ul>
        <KartuPromo promo={promo(1, { category: "Konsultasi" })} tingkat={3} />
      </ul>,
    );
    expect([...container.querySelectorAll(".situs-chip")].map((c) => c.textContent)).toEqual(["Konsultasi"]);
    expect(container.textContent).toContain("1 Desember 2026");
    expect(container.textContent).not.toMatch(POLA_HARGA);
  });
});

describe("Halaman /promo (CR-058 butir 2)", () => {
  test("daftar: judul h1, kartu h2 bertautan detail, kursor berikut ke ?kursor=", () => {
    render(<DaftarPromo promo={[promo(1), promo(2)]} kursorBerikut={id(2)} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Promo");
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["Promo sintetis 1", "Promo sintetis 2"]);
    expect(screen.getByRole("link", { name: "Promo sintetis 2" }).getAttribute("href")).toBe(`/promo/${id(2)}`);
    expect(screen.getByRole("link", { name: "Promo berikutnya" }).getAttribute("href")).toBe(`/promo?kursor=${id(2)}`);
  });

  test("kosong: pesan wajar tanpa penanda [TIDAK DIKETAHUI] dan tanpa tombol berikutnya", () => {
    const { container } = render(<DaftarPromo promo={[]} kursorBerikut={null} />);
    expect(screen.getByText("Belum ada promo yang sedang berlangsung.")).toBeDefined();
    expect(container.textContent).not.toContain("[TIDAK DIKETAHUI]");
    expect(screen.queryByRole("link", { name: "Promo berikutnya" })).toBeNull();
    expect(screen.getByRole("link", { name: /Lihat semua layanan/ }).getAttribute("href")).toBe("/layanan");
  });

  test("teks halaman tanpa harga, potongan, atau voucher; catatan hanya informasi tampil", () => {
    const { container } = render(<DaftarPromo promo={[promo(1)]} kursorBerikut={null} />);
    expect(container.textContent).toContain(CATATAN_PROMO);
    expect(container.textContent).not.toMatch(POLA_HARGA);
  });
});

describe("Detail promo (CR-058 butir 3)", () => {
  test("judul h1, chip, isi Markdown lewat renderer bersama, catatan hanya informasi, tautan kembali", () => {
    const { container } = render(<DetailPromo promo={promo(1, { category: "Lab" })} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Promo sintetis 1");
    expect(container.querySelector("strong")?.textContent).toBe("sintetis");
    expect(screen.getByRole("note").textContent).toBe(CATATAN_PROMO);
    expect(screen.getByRole("link", { name: /Semua promo/ }).getAttribute("href")).toBe("/promo");
    expect([...container.querySelectorAll(".situs-chip")].map((c) => c.textContent)).toEqual(["Promo", "Lab"]);
  });

  test("isi kosong → tanpa penanda isi kosong (promo boleh hanya judul dan gambar)", () => {
    const { container } = render(<DetailPromo promo={promo(1, { body: null })} />);
    expect(container.textContent).not.toContain("[TIDAK DIKETAHUI]");
  });

  test.each([...PAYLOAD_HTML, ...PAYLOAD_TAUTAN, ...PAYLOAD_GAMBAR])("muatan XSS di isi promo tidak aktif: %j", (markdown) => {
    const { container: halaman } = render(<DetailPromo promo={promo(1, { body: markdown })} />);
    // Kolom isi (pita judul memuat ornamen SVG dekoratif milik situs); ikon garis situs (`svg.situs-ikon`) dari kode.
    const container = halaman.querySelector(".situs-baca");
    if (container === null) throw new Error("kolom isi tidak ada");
    expect(container.querySelector("script, iframe, object, embed, style, form, input, svg:not(.situs-ikon), math, details")).toBeNull();
    for (const el of container.querySelectorAll("*")) {
      for (const a of el.attributes) expect(a.name.startsWith("on"), `${el.tagName} ${a.name}`).toBe(false);
    }
    // Tautan dan gambar hanya lewat daftar izin yang sama dengan renderer (paket bersama).
    for (const a of container.querySelectorAll("a[href]")) expect(tautanDiizinkan(a.getAttribute("href") ?? ""), a.outerHTML).toBe(true);
    for (const img of container.querySelectorAll("img")) expect(gambarDiizinkan(img.getAttribute("src") ?? ""), img.outerHTML).toBe(true);
  });
});

describe("Berlaku sampai (TD-668 Q1)", () => {
  test("tanggal panjang bahasa Indonesia dalam WIB; batas akhir eksklusif menjadi hari terakhir tayang", () => {
    // 31 Des 2026 23.59 WIB.
    expect(teksBerlakuSampai("2026-12-31T16:59:00Z")).toBe("Berlaku sampai 31 Desember 2026");
    // Selesai tepat 1 Jan 2027 00.00 WIB → hari terakhir tayang 31 Desember.
    expect(teksBerlakuSampai("2027-01-01T00:00:00+07:00")).toBe("Berlaku sampai 31 Desember 2026");
    // 31 Des 18.00 UTC sudah 1 Januari di WIB (bukan zona waktu server).
    expect(teksBerlakuSampai("2026-12-31T18:00:00Z")).toBe("Berlaku sampai 1 Januari 2027");
  });

  test("tanpa batas akhir atau nilai tidak sah → tidak menampilkan apa pun", () => {
    for (const v of [null, undefined, "", "bukan-tanggal"]) expect(teksBerlakuSampai(v)).toBeNull();
    for (const lain of [{}, { publish_end_at: null }, { publish_end_at: "bukan-tanggal" }]) {
      const { container } = render(
        <>
          <ul>
            <KartuPromo promo={promo(1, lain)} tingkat={3} />
          </ul>
          <DetailPromo promo={promo(2, lain)} />
        </>,
      );
      expect(container.textContent).not.toContain("Berlaku sampai");
      expect(container.querySelector(".situs-promo__berlaku")).toBeNull();
      cleanup();
    }
  });

  test("tampil di kartu Beranda, kartu /promo, dan detail; tanpa harga", () => {
    const berbatas = promo(1, { publish_end_at: "2026-12-31T16:59:00Z" });
    const teks = "Berlaku sampai 31 Desember 2026";
    const { container: beranda } = render(<BagianPromoBeranda promo={[berbatas, promo(2)]} />);
    expect([...beranda.querySelectorAll(".situs-promo__berlaku")].map((p) => p.textContent)).toEqual([teks]);
    cleanup();
    const { container: daftar } = render(<DaftarPromo promo={[promo(2), berbatas]} kursorBerikut={null} />);
    const kartu = [...daftar.querySelectorAll(".situs-promo")];
    expect(kartu[0]?.textContent).not.toContain("Berlaku sampai");
    expect(kartu[1]?.querySelector(".situs-promo__berlaku")?.textContent).toBe(teks);
    cleanup();
    const { container: detail } = render(<DetailPromo promo={berbatas} />);
    expect(detail.querySelector(".situs-halhero .situs-promo__berlaku")?.textContent).toBe(teks);
    expect(detail.textContent).not.toMatch(POLA_HARGA);
  });
});

describe("Navigasi (CR-058 butir 4)", () => {
  test("menu Promo ada di navigasi utama dan footer; sembilan halaman BR-130 tetap sembilan", () => {
    expect(NAV_UTAMA).toContain(NAV_PROMO);
    expect(SEMBILAN_HALAMAN).toHaveLength(9);
    expect(SEMBILAN_HALAMAN.map((h) => h.href)).not.toContain("/promo");
    render(
      <KerangkaSitus>
        <p>isi</p>
      </KerangkaSitus>,
    );
    const utama = screen.getAllByRole("navigation", { name: "Utama" })[0];
    if (utama === undefined) throw new Error("navigasi utama tidak ada");
    expect(within(utama).getByRole("link", { name: "Promo" }).getAttribute("href")).toBe("/promo");
    const kaki = screen.getByRole("navigation", { name: "Tautan kaki" });
    expect(within(kaki).getByRole("link", { name: "Promo" }).getAttribute("href")).toBe("/promo");
  });

  test("halaman detail promo menandai menu Promo aktif", () => {
    jalur.nilai = `/promo/${id(1)}`;
    render(
      <KerangkaSitus>
        <p>isi</p>
      </KerangkaSitus>,
    );
    const utama = screen.getAllByRole("navigation", { name: "Utama" })[0];
    if (utama === undefined) throw new Error("navigasi utama tidak ada");
    expect(within(utama).getAllByRole("link", { current: "page" }).map((a) => a.textContent)).toEqual(["Promo"]);
  });
});
