import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { ReactElement, ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, test, vi } from "vitest";
import AkunNonaktif from "../app/(publik)/akun-nonaktif/page.tsx";
import MasukGagal from "../app/(publik)/masuk-gagal/page.tsx";
import Galat from "../app/error.tsx";
import GalatGlobal from "../app/global-error.tsx";
import RootLayout from "../app/layout.tsx";
import TidakDitemukan from "../app/not-found.tsx";
import HalamanDaftar from "../app/(publik)/daftar/page.tsx";
import { DataTidakDitemukan } from "./DataTidakDitemukan.tsx";
import { NavSamping } from "./NavSamping.tsx";
import { CATATAN_PRIVASI, KerangkaKorporat, inisial } from "./KerangkaKorporat.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));
// Tata letak akar memanggil `connection()` (render dinamis); di luar permintaan Next diganti no-op.
vi.mock("next/server", () => ({ connection: () => Promise.resolve() }));
// next/font/local hanya bekerja di kompilator Next; di test diganti kelas variabel tiruan.
vi.mock("../app/font.ts", () => ({ fontJudul: { variable: "font-judul-uji" } }));
// 404 akar membaca kode korelasi dari header permintaan; di luar permintaan Next diganti nilai sintetis.
vi.mock("../lib/server/korelasi.ts", () => ({ korelasiPermintaan: () => Promise.resolve("uji-kode") }));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  jalur.nilai = "/";
});

describe("KerangkaKorporat", () => {
  test("landmark: tautan lewati, banner, navigasi Menu, main#isi; Keluar = formulir POST dengan csrf_token", () => {
    render(
      <KerangkaKorporat csrfToken="token-csrf-uji">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(screen.getByRole("link", { name: "Lewati ke isi" }).getAttribute("href")).toBe("#isi");
    expect(screen.getByRole("banner")).toBeDefined();
    expect(screen.getByRole("main").id).toBe("isi");
    expect(screen.getByRole("navigation", { name: "Menu" })).toBeDefined();
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    expect(form?.getAttribute("method")).toBe("post");
    expect(form?.getAttribute("action")).toBe("/auth/logout");
    expect(form?.querySelector<HTMLInputElement>("input[name=csrf_token]")?.value).toBe("token-csrf-uji");
  });

  test("enam menu berurutan (CR-039 + Profil perusahaan CR-054), semuanya tautan; halaman aktif ditandai", () => {
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const nav = screen.getByRole("navigation", { name: "Menu" });
    // Urutan DOM = urutan menu: Beranda, Pesanan, Peserta, Tagihan, Tim HR, Profil perusahaan.
    const urutan = ["Beranda", "Pesanan", "Peserta", "Tagihan", "Tim HR", "Profil perusahaan"];
    expect([...nav.children].map((e) => e.textContent)).toEqual(urutan);
    expect(within(nav).getAllByRole("link").map((a) => a.textContent)).toEqual(urutan);
    expect(within(nav).getByRole("link", { name: "Profil perusahaan" }).getAttribute("href")).toBe("/profil-perusahaan");
    expect(within(nav).getByRole("link", { name: "Peserta" }).getAttribute("href")).toBe("/peserta");
    expect(nav.querySelector(".kp-nonaktif")).toBeNull();
    expect(nav.textContent).not.toContain("segera hadir");
    expect(within(nav).getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBe("page");
    expect(within(nav).getByRole("link", { name: "Tim HR" }).getAttribute("aria-current")).toBeNull();
    // Nama lama tidak muncul lagi.
    expect(nav.textContent).not.toMatch(/Dasbor|Invoice|Kelola HR|Status verifikasi/);
  });

  test("Peserta menu aktif di /peserta dan turunannya (tambah, detail, grup)", () => {
    for (const j of ["/peserta", "/peserta/tambah", "/peserta/grup", "/peserta/grup/0193a5e6-7f00-7abc-8def-0123456789ab", "/peserta/0193a5e6-7f00-7abc-8def-0123456789ab"]) {
      jalur.nilai = j;
      const { unmount } = render(
        <KerangkaKorporat csrfToken="t">
          <p>isi</p>
        </KerangkaKorporat>,
      );
      const nav = screen.getByRole("navigation", { name: "Menu" });
      expect(within(nav).getByRole("link", { name: "Peserta" }).getAttribute("aria-current"), j).toBe("page");
      expect(within(nav).getByRole("link", { name: "Pesanan" }).getAttribute("aria-current"), j).toBeNull();
      unmount();
    }
    jalur.nilai = "/";
  });

  test("item menu tanpa halaman tetap tampil abu-abu 'segera hadir', bukan tautan (pola CR-039 untuk fitur berikutnya)", () => {
    render(<NavSamping menu={[{ label: "Beranda", href: "/", ikon: "home" }, { label: "Fitur uji", ikon: "group" }]} />);
    const nav = screen.getByRole("navigation", { name: "Menu" });
    const el = within(nav).getByText(/^Fitur uji/).closest(".kp-nonaktif");
    expect(el).not.toBeNull();
    expect(el?.hasAttribute("aria-disabled")).toBe(false);
    expect(el?.textContent).toContain("segera hadir");
    expect(el?.closest("a")).toBeNull();
    expect(el?.getAttribute("tabindex")).toBeNull();
    expect(within(nav).getAllByRole("link").map((a) => a.textContent)).toEqual(["Beranda"]);
  });

  test("Beranda tetap menu aktif di /verifikasi (dicapai dari Beranda); Tim HR aktif di /kelola-hr", () => {
    jalur.nilai = "/verifikasi";
    const { unmount } = render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    // Jejak halaman di kepala juga memuat tautan "Beranda", jadi pemeriksaan menu dibatasi ke navigasi Menu.
    const menu = () => screen.getByRole("navigation", { name: "Menu" });
    expect(within(menu()).getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBe("page");
    expect(within(menu()).getByRole("link", { name: "Tim HR" }).getAttribute("aria-current")).toBeNull();
    unmount();
    jalur.nilai = "/kelola-hr";
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(within(menu()).getByRole("link", { name: "Tim HR" }).getAttribute("aria-current")).toBe("page");
    expect(within(menu()).getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBeNull();
  });

  test("Pesanan aktif di daftar dan detail pesanan (/pesanan/{id}), Beranda tidak", () => {
    jalur.nilai = "/pesanan/0193a5e6-7f00-7abc-8def-0123456789ab";
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const menu = screen.getByRole("navigation", { name: "Menu" });
    expect(within(menu).getByRole("link", { name: "Pesanan" }).getAttribute("href")).toBe("/pesanan");
    expect(within(menu).getByRole("link", { name: "Pesanan" }).getAttribute("aria-current")).toBe("page");
    expect(within(menu).getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBeNull();
  });

  test("audit desain #6: Pesanan tetap menu aktif di Katalog (dicapai dari 'Buat pesanan')", () => {
    jalur.nilai = "/katalog";
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const menu = screen.getByRole("navigation", { name: "Menu" });
    expect(within(menu).getByRole("link", { name: "Pesanan" }).getAttribute("aria-current")).toBe("page");
  });

  test("kepala: blok merek (logo dekoratif + teks) menaut ke Beranda; Keluar tombol teks; jejak halaman berlabel", () => {
    jalur.nilai = "/pesanan/0193a5e6-7f00-7abc-8def-0123456789ab";
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const kepala = screen.getByRole("banner");
    const merek = within(kepala).getByRole("link", { name: "Ruang Sehat Member Area HR, ke Beranda" });
    expect(merek.getAttribute("href")).toBe("/");
    expect(merek.textContent).toBe("Ruang SehatMember Area HR");
    const logo = merek.querySelector("svg");
    expect(logo?.getAttribute("aria-hidden")).toBe("true");
    expect(logo?.querySelectorAll("path")).toHaveLength(3);
    expect(within(kepala).getByRole("button", { name: "Keluar" }).className).toContain("rs-btn--text");
    const jejak = within(kepala).getByRole("navigation", { name: "Lokasi halaman" });
    expect(within(jejak).getByRole("link", { name: "Pesanan" }).getAttribute("href")).toBe("/pesanan");
    expect(within(jejak).getByText("Detail pesanan").getAttribute("aria-current")).toBe("page");
    // ID di URL tidak pernah tampil di jejak.
    expect(jejak.textContent).not.toContain("0193a5e6");
  });

  test("identitas HR dan kartu perusahaan tidak dikarang: tanpa data tidak tampil; dengan data tampil", () => {
    const { container, unmount } = render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(container.querySelector(".kp-pengguna")).toBeNull();
    expect(container.querySelector(".kp-perusahaan")).toBeNull();
    unmount();
    render(
      <KerangkaKorporat
        csrfToken="t"
        identitas={{ nama: "Rina Kartika", email: "rina.k***@contoh.co.id" }}
        perusahaan={{ nama: "PT Contoh Sintetis", status: { label: "Aktif", tone: "success" } }}
      >
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(screen.getByText("Rina Kartika")).toBeDefined();
    expect(screen.getByText("RK").getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByText("rina.k***@contoh.co.id")).toBeDefined();
    expect(screen.getByText("PT Contoh Sintetis")).toBeDefined();
    expect(screen.getByText("Aktif", { selector: ".rs-badge span" })).toBeDefined();
  });

  test.each([
    ["active", "Aktif"],
    ["pending_verification", "Menunggu verifikasi"],
    ["rejected", "Ditolak"],
  ] as const)("TD-500: kartu perusahaan (%s) dan nama HR dimuat sekali dari GET /v1/corporate/me", async (status, label) => {
    const saya = vi.fn(() => Promise.resolve({ ok: true as const, data: { company: { legal_name: "PT Contoh Sintetis", status }, hr: { full_name: "Rina Kartika", member_role: "hr" as const } } }));
    const { container } = render(
      <KerangkaKorporat csrfToken="t" klienSaya={{ saya }}>
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(await screen.findByText("Rina Kartika")).toBeDefined();
    expect(screen.getByText("RK").getAttribute("aria-hidden")).toBe("true");
    expect(container.querySelector(".kp-perusahaan__nama")?.textContent).toBe("PT Contoh Sintetis");
    expect(screen.getByText(label, { selector: ".rs-badge span" })).toBeDefined();
    expect(saya).toHaveBeenCalledTimes(1);
  });

  test("TD-500 negatif: /me gagal atau nama HR kosong → tidak ada nama atau kartu karangan", async () => {
    const gagal = vi.fn(() => Promise.resolve({ ok: false as const, status: 503, kode: null, pesan: "x" }));
    const { container, unmount } = render(
      <KerangkaKorporat csrfToken="t" klienSaya={{ saya: gagal }}>
        <p>isi</p>
      </KerangkaKorporat>,
    );
    await waitFor(() => {
      expect(gagal).toHaveBeenCalled();
    });
    expect(container.querySelector(".kp-pengguna")).toBeNull();
    expect(container.querySelector(".kp-perusahaan")).toBeNull();
    unmount();
    const tanpaNama = () => Promise.resolve({ ok: true as const, data: { company: { legal_name: "PT Contoh Sintetis", status: "active" as const }, hr: { full_name: null, member_role: "hr" as const } } });
    const r = render(
      <KerangkaKorporat csrfToken="t" klienSaya={{ saya: tanpaNama }}>
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(await screen.findByText("PT Contoh Sintetis")).toBeDefined();
    expect(r.container.querySelector(".kp-pengguna")).toBeNull();
  });

  test("kerangka member area tidak memasang watermark sendiri (sekali di tata letak akar, tidak ganda; keputusan owner 2026-12-07 16:29 UTC)", () => {
    const { container } = render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(container.querySelectorAll("[data-watermark]")).toHaveLength(0);
  });

  test("kaki sidebar: catatan privasi hasil peserta (mockup, ADR-027/BR-143), di luar main dan di luar navigasi", () => {
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    expect(CATATAN_PRIVASI).toBe("Hasil pemeriksaan karyawan tidak pernah tampil di member area.");
    const catatan = screen.getByText(CATATAN_PRIVASI);
    expect(screen.getByRole("main").contains(catatan)).toBe(false);
    expect(screen.getByRole("navigation", { name: "Menu" }).contains(catatan)).toBe(false);
    expect(catatan.closest(".kp-side__catatan")?.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });

  test("isi berada dalam satu kontainer .kp-isi di dalam main", () => {
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi-uji</p>
      </KerangkaKorporat>,
    );
    expect(screen.getByText("isi-uji").closest(".kp-isi")?.parentElement).toBe(screen.getByRole("main"));
  });
});

describe("inisial", () => {
  test("dua kata pertama, huruf besar; satu kata satu huruf", () => {
    expect(inisial("rina kartika sari")).toBe("RK");
    expect(inisial("  Budi ")).toBe("B");
  });
});

describe("layar akses ditolak, akun nonaktif, galat", () => {
  test("akses ditolak = 404 (KU-03): tidak membocorkan keberadaan data, ada kode referensi", () => {
    render(<DataTidakDitemukan kode="0193a5e6-7f00-7abc-8def-0123456789ab" />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Data tidak ditemukan");
    expect(screen.getByText("Kode referensi: 0193a5e6-7f00-7abc-8def-0123456789ab")).toBeDefined();
    expect(screen.getByRole("link", { name: "Kembali ke beranda" }).getAttribute("href")).toBe("/");
    expect(document.body.textContent).not.toMatch(/tidak berhak|izin|forbidden|403|perusahaan lain/i);
  });

  test("akun nonaktif: satu pesan wireframe K01 yang sama dengan masuk gagal, tanpa menyebut nonaktif/terkunci", () => {
    render(<AkunNonaktif />);
    expect(screen.getByRole("alert").textContent).toContain("Email, password, atau kode tidak sesuai");
    expect(document.body.textContent).not.toMatch(/nonaktif|terkunci|tidak ada akun/i);
  });

  test("masuk gagal: pesan umum, ajakan masuk lagi ke /auth/login, tanpa tautan ke akun nonaktif", async () => {
    render(await MasukGagal({ searchParams: Promise.resolve({ auth_error: "failed" }) }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Masuk tidak berhasil");
    expect(screen.getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe("/auth/login");
    expect(screen.queryByRole("link", { name: /nonaktif/i })).toBeNull();
  });

  test("masuk gagal karena kedaluwarsa: pesan khusus kedaluwarsa", async () => {
    render(await MasukGagal({ searchParams: Promise.resolve({ auth_error: "expired" }) }));
    expect(screen.getByText("Proses masuk kedaluwarsa. Silakan masuk lagi.")).toBeDefined();
  });

  test("galat server: kode referensi dari digest; pesan galat internal tidak tampil", () => {
    const galat = Object.assign(new Error("connection refused 10.0.0.5 tabel corporate_member"), { digest: "1234567890" });
    render(<Galat error={galat} reset={() => undefined} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Terjadi kesalahan");
    expect(screen.getByText("Kode referensi: 1234567890")).toBeDefined();
    expect(screen.getByRole("button", { name: "Coba lagi" })).toBeDefined();
    expect(document.body.textContent).not.toMatch(/10\.0\.0\.5|corporate_member|refused/);
  });

  test("galat tanpa digest: tanpa baris kode referensi, tetap pesan umum", () => {
    render(<Galat error={new Error("rahasia")} reset={() => undefined} />);
    expect(screen.queryByText(/Kode referensi/)).toBeNull();
    expect(document.body.textContent).not.toContain("rahasia");
  });

  test("galat global: kode referensi tampil, pesan galat tidak", () => {
    const galat = Object.assign(new Error("rahasia"), { digest: "abcdef123456" });
    const html = renderToStaticMarkup(<GalatGlobal error={galat} reset={() => undefined} />);
    expect(html).toContain("Kode referensi: abcdef123456");
    expect(html).not.toContain("rahasia");
  });
});

type ElemenDenganAnak = ReactElement<{ children?: ReactNode }>;

/**
 * Render isi `<body>` tata letak akar (server component async) apa adanya ke DOM uji: elemen `html` dan `body` dari
 * hasil layout dibuka, lalu anak-anak `body` (halaman + watermark) dirender ke `document.body`.
 */
async function dokumen(isi: ReactElement): Promise<Document> {
  const html = (await RootLayout({ children: isi })) as ElemenDenganAnak;
  expect(html.type).toBe("html");
  const body = html.props.children as ElemenDenganAnak;
  expect(body.type).toBe("body");
  render(<>{body.props.children}</>);
  return document;
}

/** Watermark dekoratif tunggal di latar halaman: aria-hidden, tanpa elemen fokus, di luar `main` dan lapisan isi. */
function periksaWatermarkTunggal(doc: Document): void {
  const wm = doc.querySelectorAll("[data-watermark]");
  expect(wm).toHaveLength(1);
  const w = wm[0];
  if (w === undefined) throw new Error("watermark tidak ada");
  expect(w.getAttribute("aria-hidden")).toBe("true");
  expect(w.classList.contains("rs-watermark")).toBe(true);
  expect(w.querySelectorAll("a, button, input, [tabindex]")).toHaveLength(0);
  expect(w.closest("main")).toBeNull();
  expect(w.closest(".kp-app, .kp-side, .kp-publik, .kp-status")).toBeNull();
}

describe("watermark logo tepat satu per halaman, kanan bawah latar (keputusan owner 2026-12-07 16:29 UTC)", () => {
  test("tata letak akar memasang kelas font judul", async () => {
    const html = (await RootLayout({ children: <p>isi</p> })) as ReactElement<{ className?: string }>;
    expect(html.props.className).toBe("font-judul-uji");
  });

  test("halaman publik (daftar, akun nonaktif, masuk gagal) dan 404: tepat satu watermark dari tata letak akar", async () => {
    // FormDaftar memuat teks persetujuan lewat fetch saat dipasang; fetch nyata di jsdom bisa selesai sesudah
    // lingkungan test dibongkar (setState tanpa window, unhandled rejection). Uji ini hanya memeriksa watermark,
    // jadi fetch dibuat tidak pernah selesai.
    vi.stubGlobal("fetch", () => new Promise<Response>(() => undefined));
    const masukGagal = await MasukGagal({ searchParams: Promise.resolve({ auth_error: "failed" }) });
    for (const halaman of [<HalamanDaftar key="d" />, <AkunNonaktif key="a" />, masukGagal, await TidakDitemukan()]) {
      periksaWatermarkTunggal(await dokumen(halaman));
      cleanup();
    }
  });

  test("galat akar (di dalam tata letak akar): tepat satu watermark", async () => {
    periksaWatermarkTunggal(await dokumen(<Galat error={new Error("x")} reset={() => undefined} />));
  });

  test("halaman member area (dengan kerangka): tepat satu watermark, di latar, bukan di sidebar", async () => {
    const doc = await dokumen(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    periksaWatermarkTunggal(doc);
    expect(doc.querySelector(".kp-app")).not.toBeNull();
  });

  test("galat global (mengganti tata letak akar): watermark tetap ada, satu", () => {
    const html = renderToStaticMarkup(<GalatGlobal error={new Error("x")} reset={() => undefined} />);
    periksaWatermarkTunggal(new DOMParser().parseFromString(html, "text/html"));
  });

  test("CSS: watermark memakai ukuran dan opasitas dasar (tidak dilemahkan atau dipindah oleh korporat)", () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../app/korporat.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).not.toMatch(/watermark/);
    const tokens = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../../packages/ui/src/tokens.css"), "utf8");
    expect(tokens).toContain("--watermark-opacity: 0.1;");
    const ui = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../../packages/ui/src/ui.css"), "utf8");
    expect(ui).toMatch(/\.rs-watermark \{[^}]*position: fixed;[^}]*right: 0;[^}]*bottom: 0;[^}]*width: min\(520px, 44vw\);[^}]*pointer-events: none;/);
  });

  test("CSS: kepala dan navigasi samping arah A (gelap, garis aksen, butir aktif berbilah aksen, Keluar bergaris, cincin fokus terang)", () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../app/korporat.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\.kp-top, \.kp-side \{ --focus-ring: 0 0 0 2px var\(--c-kp-a-kepala\), 0 0 0 4px var\(--c-on-primary\); \}/);
    expect(css).toMatch(/\.kp-top \{ background: var\(--c-kp-a-kepala\); color: var\(--c-on-primary\); border-bottom: 0; box-shadow: 0 2px 0 var\(--c-kp-a-aksen\); \}/);
    expect(css).toMatch(/\.kp-side \{ background: var\(--c-kp-a-samping\);/);
    expect(css).toMatch(/\.kp-nav a\[aria-current="page"\] \{ background: var\(--c-kp-a-aktif\); color: var\(--c-on-primary\); font-weight: 700; \}/);
    expect(css).toMatch(/\.kp-nav a\[aria-current="page"\]::before \{ content: ""; [^}]*background: var\(--c-kp-a-aksen\); \}/);
    expect(css).toMatch(/\.kp-nav a:hover \{ background: var\(--c-kp-a-hover\); \}/);
    expect(css).toMatch(/\.kp-top \.rs-btn--text \{ color: var\(--c-on-primary\); border: 1px solid var\(--c-kp-a-garis\);/);
  });

  test("font judul Instrument Sans disajikan lokal (next/font/local, SRC-1000) beserta lisensi OFL; tanpa font jarak jauh", () => {
    const app = join(dirname(fileURLToPath(import.meta.url)), "../app");
    const font = readFileSync(join(app, "font.ts"), "utf8");
    expect(font).toContain('src: "./fonts/InstrumentSans-wght.woff2"');
    expect(font).not.toMatch(/https?:\/\//);
    expect(readFileSync(join(app, "fonts/InstrumentSans-wght.woff2")).subarray(0, 4).toString("latin1")).toBe("wOF2");
    expect(readFileSync(join(app, "fonts/OFL-InstrumentSans.txt"), "utf8")).toContain("SIL Open Font License, Version 1.1");
  });

});
