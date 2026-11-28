import { cleanup, render, screen, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test, vi } from "vitest";
import { selesaikanTeks, TEKS_BAWAAN, type TeksSitus } from "../konten/teks-situs.ts";
import type { Konten } from "../konten/tipe.ts";
import { BannerKeamanan } from "./BannerKeamanan.tsx";
import { Beranda, type DataBeranda } from "./Beranda.tsx";
import { DaftarLayanan } from "./DaftarLayanan.tsx";
import { HalamanLayanan } from "./Layanan.tsx";
import { KerangkaSitus } from "./KerangkaSitus.tsx";
import { SliderLayanan } from "./SliderLayanan.tsx";
import { uraiLayanan } from "../konten/struktur.ts";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));

afterEach(() => {
  cleanup();
  jalur.nilai = "/";
});

const sini = dirname(fileURLToPath(import.meta.url));
const KOSONG: DataBeranda = { beranda: null, layanan: null, untukPerusahaan: null, artikelTerbaru: [] };
const MD = ["Pengantar.", "", "## Konsultasi dokter", "", "Ringkasan A.", "", "## Pendaftaran klinik", "", "Ringkasan B.", "", "## Home visit", "", "Ringkasan C."].join("\n");
const layanan = (): Konten => ({ content_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b", content_type: "info_page", title: "Layanan", body: MD, published_at: "2026-11-20T00:00:00Z" });
const kartu = () => (uraiLayanan(MD)?.kartu ?? []).map(({ id, judul, ringkasan, ikon }) => ({ id, judul, ringkasan, ikon }));

const DARI_CMS: TeksSitus = selesaikanTeks([
  { slot: "hero_cards", fields: { card1_label: "Label satu CMS", card1_value: "Nilai satu CMS", card2_label: "Label dua CMS", card2_value: "Nilai dua CMS" } },
  { slot: "service_tabs", fields: { all: "Semua CMS", all_services: "Semua layanan CMS", consultation: "Konsultasi CMS", clinic_lab: "Klinik CMS", home_shopping: "Home CMS" } },
  { slot: "security_banner", fields: { title: "Judul banner CMS", text: "Teks banner CMS" } },
  { slot: "download_band_default", fields: { title: "Judul pita CMS", text: "Teks pita CMS" } },
  { slot: "download_band_services", fields: { title: "Judul pita layanan CMS", text: "Teks pita layanan CMS" } },
]);

describe("kartu mengambang hero (CR-043)", () => {
  const kartuMengambang = (c: HTMLElement) => [...c.querySelectorAll<HTMLElement>(".situs-mengambang")];
  const labelDanIsi = (k: HTMLElement | undefined) => [k?.querySelector(".situs-mengambang__label")?.textContent, k?.querySelector(".situs-mengambang__isi")?.textContent];

  test("kedua kartu menampilkan label DAN nilai (teks bawaan)", () => {
    const { container } = render(<Beranda data={KOSONG} />);
    const k = kartuMengambang(container);
    expect(k).toHaveLength(2);
    expect(labelDanIsi(k[0])).toEqual(["Chat & Video Privat", "Resep digital resmi"]);
    expect(labelDanIsi(k[1])).toEqual(["Biaya MCU terlihat awal", "100% Transparan"]);
    for (const t of ["Chat & Video Privat", "Resep digital resmi", "Biaya MCU terlihat awal", "100% Transparan"]) expect(screen.getByText(t)).toBeDefined();
  });

  test("kedua kartu menampilkan label dan nilai dari CMS", () => {
    const { container } = render(<Beranda data={{ ...KOSONG, teks: DARI_CMS }} />);
    const k = kartuMengambang(container);
    expect(labelDanIsi(k[0])).toEqual(["Label satu CMS", "Nilai satu CMS"]);
    expect(labelDanIsi(k[1])).toEqual(["Label dua CMS", "Nilai dua CMS"]);
  });

  test("nilai kartu kedua tidak memakai font angka: baris bernilai 0 tinggi (tidak tampil) saat font angka gagal dimuat", () => {
    const css = readFileSync(join(sini, "../app/situs.css"), "utf8");
    const aturan = css.split("\n").filter((b) => /^\.situs-mengambang[^{]*\{/.test(b));
    expect(aturan.length).toBeGreaterThan(0);
    for (const a of aturan) expect(a, a).not.toMatch(/situs-f-angka|font-angka/);
  });
});

describe("teks CMS di komponen (CR-043)", () => {
  test("tab: nama dari CMS di penggeser Beranda dan di halaman Layanan; pemetaan kategori tetap di kode", () => {
    render(<SliderLayanan kartu={kartu()} kepala={<h2>x</h2>} label={DARI_CMS.tab} />);
    const tab = within(screen.getByRole("tablist")).getAllByRole("tab").map((t) => t.textContent);
    expect(tab).toEqual(["Semua CMS", "Konsultasi CMS", "Klinik CMS", "Home CMS"]);
    cleanup();
    render(<HalamanLayanan konten={layanan()} tab={DARI_CMS.tab} />);
    expect(within(screen.getByRole("tablist")).getAllByRole("tab").map((t) => t.textContent)).toEqual(["Semua layanan CMS", "Konsultasi CMS", "Klinik CMS", "Home CMS"]);
    // Lencana kategori di kartu memakai nama CMS yang sama.
    expect(screen.getAllByText("Klinik CMS").length).toBeGreaterThan(1);
  });

  test("tanpa teks CMS: nama tab bawaan (Semua / Semua layanan / Konsultasi / Klinik & Lab / Home & Belanja)", () => {
    render(<SliderLayanan kartu={kartu()} kepala={<h2>x</h2>} />);
    expect(within(screen.getByRole("tablist")).getAllByRole("tab").map((t) => t.textContent)).toEqual(["Semua", "Konsultasi", "Klinik & Lab", "Home & Belanja"]);
    cleanup();
    render(<DaftarLayanan kartu={kartu()} />);
    expect(within(screen.getByRole("tablist")).getAllByRole("tab")[0]?.textContent).toBe("Semua layanan");
  });

  test("banner keamanan: teks CMS dan bawaan", () => {
    render(<BannerKeamanan teks={DARI_CMS.bannerKeamanan} />);
    expect(screen.getByRole("heading", { name: "Judul banner CMS" })).toBeDefined();
    expect(screen.getByText("Teks banner CMS")).toBeDefined();
    cleanup();
    render(<BannerKeamanan />);
    expect(screen.getByRole("heading", { name: TEKS_BAWAAN.bannerKeamanan.judul })).toBeDefined();
    expect(screen.getByText(TEKS_BAWAAN.bannerKeamanan.isi)).toBeDefined();
  });

  test("pita unduh: bawaan dan per halaman dari CMS; halaman tanpa teks CMS memakai bawaan halaman itu", () => {
    const tampil = () => render(<KerangkaSitus teksBand={DARI_CMS.band}><p>isi</p></KerangkaSitus>);
    tampil();
    expect(screen.getByRole("heading", { name: "Judul pita CMS" })).toBeDefined();
    cleanup();
    jalur.nilai = "/layanan";
    tampil();
    expect(screen.getByRole("heading", { name: "Judul pita layanan CMS" })).toBeDefined();
    expect(screen.getByText("Teks pita layanan CMS")).toBeDefined();
    cleanup();
    jalur.nilai = "/kontak";
    tampil();
    // Slot Kontak tidak diisi CMS: bawaan halaman Kontak.
    expect(screen.getByRole("heading", { name: TEKS_BAWAAN.band.halaman["/kontak"]?.judul ?? "" })).toBeDefined();
  });

  test("teks polos: tanda HTML dan entitas dari data tidak pernah menjadi elemen", () => {
    const jahat = { judul: '<img src=x onerror="alert(1)">', isi: "<script>alert(1)</script> &amp;" };
    const { container } = render(<BannerKeamanan teks={jahat} />);
    expect(container.querySelector("img, script")).toBeNull();
    expect(container.querySelector("h2")?.textContent).toBe(jahat.judul);
    expect(container.querySelector("p")?.textContent).toBe(jahat.isi);
    cleanup();
    const { container: c2 } = render(<Beranda data={{ ...KOSONG, teks: { ...TEKS_BAWAAN, kartuHero: [{ label: "<b>x</b>", isi: "<i>y</i>" }, { label: "a", isi: "b" }] } }} />);
    expect(c2.querySelector(".situs-mengambang b, .situs-mengambang i")).toBeNull();
    expect(c2.querySelector(".situs-mengambang__label")?.textContent).toBe("<b>x</b>");
  });
});
