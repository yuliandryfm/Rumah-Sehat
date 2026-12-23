import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { menuUntuk, type ItemNav } from "../lib/navigasi.ts";
import { hitungTabMuat, jumlahGabungan, NavTab } from "./NavTab.tsx";
import type * as ModulPenyedia from "./PenyediaAntrean.tsx";
import type { DataAntrean } from "./PenyediaAntrean.tsx";

type ModulAntrean = typeof ModulPenyedia;

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));
// Data antrean yang dapat diganti per test (angka tab berubah = pemicu ukur ulang); bawaan kosong seperti tanpa penyedia.
const antrean = vi.hoisted((): { data: DataAntrean } => ({ data: { dimuatPada: null } }));
vi.mock("./PenyediaAntrean.tsx", async (asli) => ({
  ...(await asli<ModulAntrean>()),
  useAntrean: () => ({ data: antrean.data }),
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  jalur.nilai = "/";
  antrean.data = { dimuatPada: null };
});

describe("hitungTabMuat (TD-658: prioritas + Lainnya)", () => {
  test("semua muat: semua tampil, tanpa Lainnya", () => {
    expect(hitungTabMuat(500, [100, 100, 100, 100], 4, 90)).toBe(4);
    // Tepat muat (dengan toleransi subpiksel) tetap dihitung muat.
    expect(hitungTabMuat(412, [100, 100, 100, 100], 4, 90)).toBe(4);
    expect(hitungTabMuat(411.6, [100, 100, 100, 100], 4, 90)).toBe(4);
  });

  test("tidak muat: tab berurutan selama masih ada ruang untuk tombol Lainnya", () => {
    // Lainnya 90 + (100 + 4) * 2 = 298 <= 300; tab ketiga tidak muat.
    expect(hitungTabMuat(300, [100, 100, 100, 100], 4, 90)).toBe(2);
    // Tab pertama yang tidak muat menghentikan perhitungan (urutan menu dipertahankan, tanpa lompat ke tab sempit).
    expect(hitungTabMuat(300, [100, 200, 20, 20], 4, 90)).toBe(1);
  });

  test("negatif: ruang sangat sempit menyisakan Lainnya saja; tata letak belum ada (server, jsdom) = semua tampil", () => {
    expect(hitungTabMuat(120, [100, 100], 4, 100)).toBe(0);
    expect(hitungTabMuat(0, [100, 100, 100], 4, 90)).toBe(3);
    expect(hitungTabMuat(-5, [100], 4, 90)).toBe(1);
    expect(hitungTabMuat(300, [], 4, 90)).toBe(0);
  });

  test("jumlahGabungan: total angka di panel; '+' bila salah satunya batas bawah; tanpa angka = null", () => {
    expect(jumlahGabungan([null, "3", "2"])).toBe("5");
    expect(jumlahGabungan(["20+", "1"])).toBe("21+");
    expect(jumlahGabungan([null, null])).toBeNull();
    expect(jumlahGabungan([])).toBeNull();
  });
});

const MENU_VERIFIKATOR = menuUntuk(["Verifikator"]);

/**
 * Tata letak tiruan untuk jsdom (tanpa mesin tata letak): navigasi selebar `lebarNav`, setiap tab 100 px, tombol
 * Lainnya 90 px, jarak 0 (gaya tidak dimuat di jsdom).
 */
function tataLetak(lebarNav: number) {
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
    return this.classList.contains("bo-tabs") ? lebarNav : 0;
  });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const lebar = this.classList.contains("bo-tabs__item") ? 100 : this.classList.contains("bo-lainnya") ? 90 : 0;
    return { width: lebar, height: 40, top: 0, left: 0, right: lebar, bottom: 40, x: 0, y: 0, toJSON: () => ({}) };
  });
}

const namaTautan = (wadah: HTMLElement) => within(wadah).queryAllByRole("link").map((a) => a.getAttribute("aria-label"));

describe("NavTab Verifikator (TD-658): semua menu terjangkau tanpa terpotong", () => {
  test("Verifikator punya 10 menu; tanpa tata letak (render server/jsdom) semuanya tampil di baris dan tidak ada Lainnya", () => {
    expect(MENU_VERIFIKATOR.map((i) => i.label)).toEqual([
      "Beranda",
      "Verifikasi identitas",
      "Verifikasi perusahaan",
      "Daftar perusahaan",
      "Perubahan data perusahaan",
      "Pemulihan akses HR",
      "Pendaftaran rekanan",
      "Verifikasi tenaga kesehatan",
      "Keuangan rekanan",
      "Pemantauan integrasi",
    ]);
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    const nav = screen.getByRole("navigation", { name: "Menu" });
    expect(namaTautan(nav)).toEqual(MENU_VERIFIKATOR.map((i) => i.label));
    expect(screen.queryByRole("button", { name: /^Lainnya/ })).toBeNull();
  });

  test("lebar cukup: semua tab tampil, tanpa Lainnya", () => {
    tataLetak(1100);
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    expect(namaTautan(screen.getByRole("navigation", { name: "Menu" }))).toHaveLength(10);
    expect(screen.queryByRole("button", { name: /^Lainnya/ })).toBeNull();
  });

  test("lebar kurang: tab sisa pindah ke panel Lainnya; panel tertutup sampai tombol ditekan; urutan menu tetap", () => {
    // 500 px: Lainnya 90 + 4 tab * 100 = 490 <= 500; enam tab sisanya di panel.
    tataLetak(500);
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    const nav = screen.getByRole("navigation", { name: "Menu" });
    const tombol = within(nav).getByRole("button", { name: "Lainnya: 6 menu" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(namaTautan(nav)).toEqual(["Beranda", "Verifikasi identitas", "Verifikasi perusahaan", "Daftar perusahaan"]);
    const panel = document.getElementById(tombol.getAttribute("aria-controls") ?? "");
    expect(panel?.hidden).toBe(true);

    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    expect(panel?.hidden).toBe(false);
    // Semua 10 menu terjangkau: 4 di baris + 6 di panel, dengan label lengkap, urutan menu dipertahankan.
    expect(namaTautan(nav)).toEqual(MENU_VERIFIKATOR.map((i) => i.label));
    // Urutan DOM = urutan fokus: tab tampil, tombol Lainnya, lalu tautan panel.
    const fokus = [...nav.querySelectorAll("a, button")].map((el) => el.getAttribute("aria-label"));
    expect(fokus).toEqual(["Beranda", "Verifikasi identitas", "Verifikasi perusahaan", "Daftar perusahaan", "Lainnya: 6 menu", "Perubahan data perusahaan", "Pemulihan akses HR", "Pendaftaran rekanan", "Verifikasi tenaga kesehatan", "Keuangan rekanan", "Pemantauan integrasi"]);
  });

  test("negatif (TD-1500): angka di tombol Lainnya ikut diukur, baris tab tidak melebihi navigasi", () => {
    // Tombol Lainnya berangka 30 px lebih lebar. Diukur tanpa angka (90 px) muat 4 tab, lalu tombol yang tampil berangka
    // 3 (Pemulihan akses HR di panel) menjadi 120 px: 4 * 100 + 120 = 520 > 500 dan halaman ponsel melebar.
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("bo-tabs") ? 500 : 0;
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const lebar = this.classList.contains("bo-tabs__item") ? 100 : this.classList.contains("bo-lainnya") ? (this.querySelector(".bo-n") === null ? 90 : 120) : 0;
      return { width: lebar, height: 40, top: 0, left: 0, right: lebar, bottom: 40, x: 0, y: 0, toJSON: () => ({}) };
    });
    antrean.data = { dimuatPada: null, pemulihan: { items: [], hasMore: false, total: 3 } };
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    const nav = screen.getByRole("navigation", { name: "Menu" });
    const tombol = within(nav).getByRole("button", { name: "Lainnya: 7 menu, 3 menunggu" });
    const tab = nav.querySelectorAll(":scope > .bo-tabs__item");
    expect(tab).toHaveLength(3);
    expect(tab.length * 100 + (tombol.closest(".bo-lainnya")?.getBoundingClientRect().width ?? Number.POSITIVE_INFINITY)).toBeLessThanOrEqual(500);
  });

  test("Escape menutup panel dan mengembalikan fokus ke tombol; klik di luar menutup panel", () => {
    tataLetak(500);
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    const tombol = screen.getByRole("button", { name: /^Lainnya/ });
    fireEvent.click(tombol);
    const tautan = screen.getByRole("link", { name: "Keuangan rekanan" });
    tautan.focus();
    fireEvent.keyDown(tautan, { key: "Escape" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(tombol);

    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    fireEvent.pointerDown(document.body);
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
  });

  test("halaman aktif di panel: tautan panel aria-current, tombol Lainnya menandai berisi halaman ini", () => {
    jalur.nilai = "/rekanan-keuangan/abc";
    tataLetak(500);
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    const tombol = screen.getByRole("button", { name: "Lainnya: 6 menu, berisi halaman ini" });
    expect(tombol.classList.contains("bo-lainnya__tombol--aktif")).toBe(true);
    fireEvent.click(tombol);
    expect(screen.getByRole("link", { name: "Keuangan rekanan" }).getAttribute("aria-current")).toBe("page");
    expect(screen.getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBeNull();
  });

  test("lebar berubah: ukur ulang (ResizeObserver) mengembalikan tab ke baris", () => {
    let lebar = 500;
    let laporkan: (() => void) | undefined;
    // ResizeObserver tiruan: melaporkan lebar navigasi saat ini (tab tidak berubah lebar).
    class RoTiruan {
      private readonly diamati = new Set<Element>();
      constructor(cb: (entri: { target: Element; contentRect: { width: number } }[]) => void) {
        laporkan = () => {
          cb([...this.diamati].map((t) => ({ target: t, contentRect: { width: t.classList.contains("bo-tabs") ? lebar : 100 } })));
        };
      }
      observe(el: Element) {
        this.diamati.add(el);
      }
      unobserve(el: Element) {
        this.diamati.delete(el);
      }
      disconnect() {
        this.diamati.clear();
      }
    }
    vi.stubGlobal("ResizeObserver", RoTiruan);
    const panggil = () => laporkan?.();
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("bo-tabs") ? lebar : 0;
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const w = this.classList.contains("bo-tabs__item") ? 100 : this.classList.contains("bo-lainnya") ? 90 : 0;
      return { width: w, height: 40, top: 0, left: 0, right: w, bottom: 40, x: 0, y: 0, toJSON: () => ({}) };
    });
    render(<NavTab menu={MENU_VERIFIKATOR} />);
    act(() => panggil());
    expect(screen.getByRole("button", { name: "Lainnya: 6 menu" })).toBeDefined();
    // Laporan ulang tanpa perubahan lebar tidak memicu ukur ulang (tanpa putaran tak berujung).
    act(() => panggil());
    expect(screen.getByRole("button", { name: "Lainnya: 6 menu" })).toBeDefined();
    lebar = 1100;
    act(() => panggil());
    expect(screen.queryByRole("button", { name: /^Lainnya/ })).toBeNull();
    expect(namaTautan(screen.getByRole("navigation", { name: "Menu" }))).toHaveLength(10);
    vi.unstubAllGlobals();
  });

  test("label pendek hanya tampilan: nama aksesibel tab tetap label lengkap (WCAG 2.5.3)", () => {
    const menu: readonly ItemNav[] = MENU_VERIFIKATOR.filter((i) => i.labelPendek !== undefined);
    render(<NavTab menu={menu} />);
    for (const i of menu) {
      const a = screen.getByRole("link", { name: i.label });
      expect(a.querySelector(".bo-tab__pendek")?.getAttribute("aria-hidden")).toBe("true");
      expect(i.label.toLowerCase()).toContain((i.labelPendek ?? "").toLowerCase());
    }
  });

  test("negatif: ukur ulang (angka antrean berubah) tidak menjatuhkan fokus papan ketik dan tidak menutup panel", () => {
    tataLetak(500);
    const { rerender } = render(<NavTab menu={MENU_VERIFIKATOR} />);
    const tombol = screen.getByRole("button", { name: "Lainnya: 6 menu" });
    fireEvent.click(tombol);
    const tautan = screen.getByRole("link", { name: "Pemulihan akses HR" });
    act(() => {
      tautan.focus();
    });
    // Polling antrean: angka Pemulihan berubah sementara panel terbuka dan fokus di tautan panel.
    antrean.data = { dimuatPada: null, pemulihan: { items: [], hasMore: false, total: 3 } };
    rerender(<NavTab menu={MENU_VERIFIKATOR} />);
    const sesudah = screen.getByRole("link", { name: "Pemulihan akses HR, 3 menunggu" });
    expect(sesudah).toBe(tautan);
    expect(document.activeElement).toBe(tautan);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    expect(tombol.closest(".bo-lainnya")?.hasAttribute("inert")).toBe(false);
    expect(screen.getByRole("button", { name: "Lainnya: 6 menu, 3 menunggu" })).toBe(tombol);

    // Fokus di tombol Lainnya (panel tertutup) juga bertahan saat angka berubah lagi.
    fireEvent.keyDown(tautan, { key: "Escape" });
    expect(document.activeElement).toBe(tombol);
    antrean.data = { dimuatPada: null, pemulihan: { items: [], hasMore: false, total: 5 } };
    rerender(<NavTab menu={MENU_VERIFIKATOR} />);
    expect(document.activeElement).toBe(tombol);
    expect(tombol.closest(".bo-lainnya")?.hasAttribute("inert")).toBe(false);

    // Fokus keluar dari navigasi: ukur ulang menyusul dengan angka terbaru.
    act(() => {
      tombol.blur();
    });
    expect(screen.getByRole("button", { name: "Lainnya: 6 menu, 5 menunggu" })).toBeDefined();
  });
});
