import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { renderToString } from "react-dom/server";
import { StrictMode } from "react";
import axe from "axe-core";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(publik)/bantuan-akses/batal/page.tsx";
import { PESAN_TERHUBUNG_BATAL, PESAN_TIDAK_BERLAKU, galatBatal, type KlienBantuan } from "../../lib/bantuan-akses/klien.ts";
import { BatalPemulihan } from "./BatalPemulihan.tsx";

const TOKEN = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";
const PATH = "/bantuan-akses/batal";
const SARAN = 'Bila bukan Anda, segera atur ulang password lewat "Lupa kata sandi?" di halaman masuk Member Area HR Ruang Sehat dan hubungi Layanan Pelanggan Ruang Sehat.';

beforeAll(() => {
  document.documentElement.lang = "id";
});
beforeEach(() => {
  window.history.replaceState(null, "", "/");
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function klien(o: Partial<KlienBantuan> = {}): KlienBantuan {
  return {
    ajukan: vi.fn<KlienBantuan["ajukan"]>(),
    batalkan: vi.fn<KlienBantuan["batalkan"]>(() => Promise.resolve({ ok: true, data: null })),
    ...o,
  };
}
const buka = (url: string) => {
  window.history.replaceState({ __router: "state" }, "", url);
};
const tombol = () => screen.queryByRole("button", { name: "Bukan saya, batalkan" });

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

// trace: ADR-032 7.3 Masa tunggu langkah 1 (tautan "Bukan saya, batalkan")
describe("BatalPemulihan: membaca token dari fragmen (KEPUTUSAN-1006)", () => {
  test("halaman: judul, penjelasan, metadata referrer no-referrer (lapis tambahan S-05), tanpa penjaga sesi", async () => {
    expect(halaman.metadata).toEqual({ title: "Batalkan permintaan pemulihan akses", referrer: "no-referrer" });
    expect(halaman.default.constructor.name).not.toBe("AsyncFunction");
    buka(`${PATH}#t=${TOKEN}`);
    render(<halaman.default />);
    expect(screen.getByRole("heading", { level: 1, name: "Batalkan permintaan pemulihan akses" })).toBeDefined();
    expect(screen.getByText(/Anda membuka tautan dari email pemberitahuan pemulihan akses/)).toBeDefined();
    expect(await screen.findByRole("button", { name: "Bukan saya, batalkan" })).toBeDefined();
  });

  test("negatif (S-05): fragmen dan query dibuang lewat replaceState SEBELUM tombol dirender; state router dipertahankan", async () => {
    buka(`${PATH}?utm=x#t=${TOKEN}`);
    const asli = window.history.replaceState.bind(window.history);
    const panggilan: { url: string; adaTombol: boolean; state: unknown }[] = [];
    vi.spyOn(window.history, "replaceState").mockImplementation((state: unknown, unused: string, url?: string | URL | null) => {
      panggilan.push({ url: String(url), adaTombol: tombol() !== null, state });
      asli(state, unused, url);
    });
    render(<BatalPemulihan klien={klien()} />);
    expect(await screen.findByRole("button", { name: "Bukan saya, batalkan" })).toBeDefined();
    expect(panggilan).toEqual([
      { url: PATH, adaTombol: false, state: { __router: "state" } },
      { url: PATH, adaTombol: false, state: { __router: "state" } },
    ]);
    expect(window.location.href).toBe(`${window.location.origin}${PATH}`);
    expect(window.location.hash).toBe("");
  });

  test("negatif (R-01): router Next.js disinkronkan dengan replaceState kedua TANPA __NA sesudah giliran efek; tombol baru tampil sesudahnya", async () => {
    // State berbentuk entri riwayat App Router: `__NA` membuat patch Next.js melewati sinkronisasi pada panggilan pertama.
    window.history.replaceState({ __NA: true, __PRIVATE_NEXTJS_INTERNALS_TREE: { pohon: 1 } }, "", `${PATH}#t=${TOKEN}`);
    const asli = window.history.replaceState.bind(window.history);
    const panggilan: { url: string; adaTombol: boolean; state: unknown; sinkron: boolean }[] = [];
    let efekSelesai = false;
    vi.spyOn(window.history, "replaceState").mockImplementation((state: unknown, unused: string, url?: string | URL | null) => {
      panggilan.push({ url: String(url), adaTombol: tombol() !== null, state, sinkron: !efekSelesai });
      asli(state, unused, url);
    });
    render(<BatalPemulihan klien={klien()} />);
    efekSelesai = true;
    expect(panggilan).toHaveLength(1);
    expect(tombol()).toBeNull();
    expect(await screen.findByRole("button", { name: "Bukan saya, batalkan" })).toBeDefined();
    expect(panggilan).toEqual([
      { url: PATH, adaTombol: false, state: { __NA: true, __PRIVATE_NEXTJS_INTERNALS_TREE: { pohon: 1 } }, sinkron: true },
      { url: PATH, adaTombol: false, state: { __PRIVATE_NEXTJS_INTERNALS_TREE: { pohon: 1 } }, sinkron: false },
    ]);
    for (const p of panggilan) expect(JSON.stringify(p)).not.toContain(TOKEN);
  });

  test("negatif: dibuka tanpa klik → nol panggilan API (pemindai tautan email)", async () => {
    const batalkan = vi.fn<KlienBantuan["batalkan"]>(() => Promise.resolve({ ok: true, data: null }));
    const k = klien({ batalkan });
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={k} />);
    await screen.findByRole("button", { name: "Bukan saya, batalkan" });
    expect(batalkan).not.toHaveBeenCalled();
  });

  test("StrictMode (efek ganda di development): token tetap terbaca sekali, tombol tampil", async () => {
    buka(`${PATH}#t=${TOKEN}`);
    render(
      <StrictMode>
        <BatalPemulihan klien={klien()} />
      </StrictMode>,
    );
    expect(await screen.findByRole("button", { name: "Bukan saya, batalkan" })).toBeDefined();
  });

  test.each([
    ["token di query, bukan fragmen", `${PATH}?t=${TOKEN}`],
    ["tanpa fragmen", PATH],
    ["42 karakter", `${PATH}#t=${TOKEN.slice(1)}`],
    ["44 karakter", `${PATH}#t=${TOKEN}A`],
    ["karakter di luar base64url", `${PATH}#t=${TOKEN.slice(0, 42)}+`],
    ["kunci lain", `${PATH}#token=${TOKEN}`],
  ])("negatif: %s → pesan tidak berlaku, tanpa tombol, tanpa panggilan API; URL dibersihkan", async (_nama, url) => {
    const batalkan = vi.fn<KlienBantuan["batalkan"]>(() => Promise.resolve({ ok: true, data: null }));
    const k = klien({ batalkan });
    buka(url);
    render(<BatalPemulihan klien={k} />);
    expect(await screen.findByText(PESAN_TIDAK_BERLAKU)).toBeDefined();
    expect(tombol()).toBeNull();
    expect(batalkan).not.toHaveBeenCalled();
    expect(window.location.href).toBe(`${window.location.origin}${PATH}`);
  });

  test("negatif: token tidak ada di DOM, URL, localStorage, atau sessionStorage", async () => {
    const tulis = vi.spyOn(Storage.prototype, "setItem");
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={klien()} />);
    await screen.findByRole("button", { name: "Bukan saya, batalkan" });
    expect(document.documentElement.outerHTML).not.toContain(TOKEN);
    expect(window.location.href).not.toContain(TOKEN);
    expect(tulis).not.toHaveBeenCalled();
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });

  test("HTML SSR: tanpa tombol dan tanpa token (token dibaca hanya di peramban sesudah fragmen dibuang)", () => {
    const html = renderToString(<BatalPemulihan klien={klien()} />);
    expect(html).not.toContain("<button");
    expect(html).toContain("Batalkan permintaan pemulihan akses");
  });
});

describe("BatalPemulihan: klik eksplisit dan respons", () => {
  test("klik → POST dengan token dari fragmen → dibatalkan, saran atur ulang password (Q-U2), tautan ajukan baru", async () => {
    const batalkan = vi.fn<KlienBantuan["batalkan"]>(() => Promise.resolve({ ok: true, data: null }));
    const k = klien({ batalkan });
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={k} />);
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    const judul = await screen.findByRole("heading", { level: 1, name: "Permintaan pemulihan akses dibatalkan" });
    await waitFor(() => {
      expect(document.activeElement).toBe(judul);
    });
    expect(batalkan).toHaveBeenCalledTimes(1);
    expect(batalkan).toHaveBeenCalledWith(TOKEN);
    expect(screen.getByRole("status").textContent).toBe(SARAN);
    expect(screen.getByRole("link", { name: "Ajukan permintaan baru" }).getAttribute("href")).toBe("/bantuan-akses");
  });

  test("negatif: 404 → pesan seragam tidak berlaku yang sama, tombol hilang", async () => {
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={klien({ batalkan: () => Promise.resolve(galatBatal(404)) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    expect(await screen.findByText(PESAN_TIDAK_BERLAKU)).toBeDefined();
    expect(tombol()).toBeNull();
  });

  test("negatif (S-04): 429 → pesan dengan jalur lain; token tetap di memori sehingga klik ulang mengirim token yang sama", async () => {
    const batalkan = vi
      .fn<KlienBantuan["batalkan"]>()
      .mockResolvedValueOnce(galatBatal(429))
      .mockResolvedValueOnce({ ok: true, data: null });
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={klien({ batalkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    expect(await screen.findByText(/masuk ke Member Area HR dan batalkan dari pemberitahuan di sana, atau hubungi Layanan Pelanggan/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Bukan saya, batalkan" }));
    await screen.findByRole("heading", { level: 1, name: "Permintaan pemulihan akses dibatalkan" });
    expect(batalkan.mock.calls).toEqual([[TOKEN], [TOKEN]]);
  });

  test.each([
    [0, PESAN_TERHUBUNG_BATAL],
    [503, "Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti."],
  ])("negatif: gagal %s → pesan umum, tombol tetap ada", async (status, pesan) => {
    const h = status === 0 ? { ok: false as const, status: 0, pesan: PESAN_TERHUBUNG_BATAL, isian: {} } : galatBatal(status);
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={klien({ batalkan: () => Promise.resolve(h) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    expect(await screen.findByText(pesan)).toBeDefined();
    expect(tombol()).not.toBeNull();
  });

  test("tombol terkunci selama pengiriman; klik ganda tidak mengirim dua kali", async () => {
    const batalkan = vi.fn<KlienBantuan["batalkan"]>(() => new Promise(() => undefined));
    buka(`${PATH}#t=${TOKEN}`);
    render(<BatalPemulihan klien={klien({ batalkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    const b = await screen.findByRole("button", { name: "Membatalkan..." });
    fireEvent.click(b);
    expect(batalkan).toHaveBeenCalledTimes(1);
  });
});

describe("BatalPemulihan: aksesibilitas otomatis (axe-core)", () => {
  test("siap, tidak berlaku, dan dibatalkan: tanpa pelanggaran", async () => {
    buka(`${PATH}#t=${TOKEN}`);
    const r = render(<halaman.default />);
    await screen.findByRole("button", { name: "Bukan saya, batalkan" });
    expect(await pelanggaranA11y(r.container)).toEqual([]);
    cleanup();
    buka(PATH);
    const r2 = render(<halaman.default />);
    await screen.findByText(PESAN_TIDAK_BERLAKU);
    expect(await pelanggaranA11y(r2.container)).toEqual([]);
    cleanup();
    buka(`${PATH}#t=${TOKEN}`);
    const r3 = render(
      <main>
        <BatalPemulihan klien={klien()} />
      </main>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Bukan saya, batalkan" }));
    await screen.findByRole("heading", { level: 1, name: "Permintaan pemulihan akses dibatalkan" });
    expect(await pelanggaranA11y(r3.container)).toEqual([]);
  });
});
