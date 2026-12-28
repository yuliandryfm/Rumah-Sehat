import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { ReactElement, ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, test, vi } from "vitest";
import MasukGagal from "../app/(publik)/masuk-gagal/page.tsx";
import AkunNonaktif from "../app/(publik)/akun-nonaktif/page.tsx";
import SesiBerakhir from "../app/(publik)/sesi-berakhir/page.tsx";
import Galat from "../app/error.tsx";
import GalatGlobal from "../app/global-error.tsx";
import RootLayout from "../app/layout.tsx";
import type { ItemNav, KodeAplikasi } from "../lib/navigasi.ts";
import { DataTidakDitemukan } from "./DataTidakDitemukan.tsx";
import { KerangkaBackoffice } from "./KerangkaBackoffice.tsx";
import type { KlienBeranda } from "./PenyediaAntrean.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));
// Tata letak akar memanggil `connection()` (render dinamis); di luar permintaan Next diganti no-op.
vi.mock("next/server", () => ({ connection: () => Promise.resolve() }));
// next/font/local hanya bekerja di kompilator Next; di test diganti kelas variabel tiruan.
vi.mock("../app/font.ts", () => ({ fontJudul: { variable: "font-judul-uji" } }));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  jalur.nilai = "/";
});

const MENU: readonly ItemNav[] = [
  { href: "/", label: "Beranda", untuk: "semua" },
  { href: "/uji", label: "Menu Verifikator", untuk: ["Verifikator"], aplikasi: "patient_app" },
  { href: "/uji-korporat", label: "Menu Korporat", untuk: ["Verifikator"], aplikasi: "corporate_web" },
];

const SEMUA: readonly KodeAplikasi[] = ["patient_app", "practitioner_app", "corporate_web", "partner_portal", "public_site", "general"];

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });

/** Klien angka antrean tiruan (tanpa fetch): antrean identitas berisi `n` butir. */
function klienUji(n = 0, hasMore = false): KlienBeranda & { panggil: string[] } {
  const panggil: string[] = [];
  const item = Array.from({ length: n }, (_, i) => ({
    identity_verification_request_id: `id-${String(i)}`,
    full_name: `Pasien Sintetis ${String(i)}`,
    document_type: "ktp",
    submitted_at: "2027-03-01T01:00:00Z",
  })) as never[];
  return {
    panggil,
    identitas: () => (panggil.push("identitas"), ok({ items: item, hasMore })),
    perusahaan: () => (panggil.push("perusahaan"), ok({ items: [], hasMore: false })),
    pemulihan: () => (panggil.push("pemulihan"), ok({ items: [], hasMore: false })),
    persetujuan: () => (panggil.push("persetujuan"), ok([])),
    ringkasanMutasi: () => (panggil.push("ringkasanMutasi"), ok({ pending_count: 0, follow_up_count: 0, unallocated_idr: 0 })),
    ringkasanAntrean: () => (panggil.push("ringkasanAntrean"), ok({ as_of: "2027-03-01T07:20:00Z", queues: [] })),
    keputusan: () => (panggil.push("keputusan"), ok({ total: 0, dates: [], daily_totals: [], series: [] })),
    invoiceTerlambat: () => (panggil.push("invoiceTerlambat"), ok({ as_of_date: "2027-03-01", overdue_count: 0, overdue_total_idr: 0, items: [] })),
  };
}

describe("KerangkaBackoffice (CR-055 arah 4 hijau: pita tab di atas, tanpa navigasi samping)", () => {
  test("landmark: tautan lewati, banner, navigasi Menu, main#isi; Keluar = formulir POST dengan csrf_token", () => {
    render(
      <KerangkaBackoffice profil={null} csrfToken="token-csrf-uji" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    expect(screen.getByRole("link", { name: "Lewati ke isi" }).getAttribute("href")).toBe("#isi");
    expect(screen.getByRole("banner")).toBeDefined();
    expect(screen.getByRole("main").id).toBe("isi");
    expect(screen.getAllByRole("navigation")).toHaveLength(1);
    expect(screen.getByRole("navigation", { name: "Menu" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Ruang Sehat Back Office, ke pilihan aplikasi" }).getAttribute("href")).toBe("/");
    const tombol = screen.getByRole("button", { name: "Keluar" });
    const form = tombol.closest("form");
    expect(form?.getAttribute("method")).toBe("post");
    expect(form?.getAttribute("action")).toBe("/auth/logout");
    expect(form?.querySelector<HTMLInputElement>("input[name=csrf_token]")?.value).toBe("token-csrf-uji");
  });

  test("TD-585: Keluar dikirim → tombol berstatus memuat dan terkunci, kiriman kedua dibatalkan; bfcache memulihkan", () => {
    render(
      <KerangkaBackoffice profil={null} csrfToken="token-csrf-uji" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    if (form === null) throw new Error("formulir tidak ada");
    expect(fireEvent.submit(form)).toBe(true);
    const tombol = screen.getByRole("button", { name: "Sedang keluar..." });
    expect(tombol.getAttribute("aria-busy")).toBe("true");
    expect(tombol.getAttribute("aria-disabled")).toBe("true");
    expect(tombol.querySelector(".rs-spinner")).not.toBeNull();
    expect(fireEvent.submit(form)).toBe(false);
    expect(fireEvent.click(tombol)).toBe(false);
    act(() => {
      const e = new Event("pageshow") as PageTransitionEvent;
      Object.defineProperty(e, "persisted", { value: true });
      window.dispatchEvent(e);
    });
    expect(screen.getByRole("button", { name: "Keluar" }).getAttribute("aria-busy")).toBeNull();
  });

  test("CR-063: tab = Beranda aplikasi + menu aplikasi dari URL yang boleh dilihat sub-peran; halaman aktif aria-current", () => {
    jalur.nilai = "/uji/detail";
    render(
      <KerangkaBackoffice profil={{ email: "admin@contoh.id", subPeran: ["Verifikator"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const nav = screen.getByRole("navigation", { name: "Menu" });
    expect(within(nav).getAllByRole("link").map((a) => a.getAttribute("aria-label"))).toEqual(["Beranda", "Menu Verifikator"]);
    expect(within(nav).getByRole("link", { name: "Beranda" }).getAttribute("href")).toBe("/aplikasi/pasien");
    expect(within(nav).getByRole("link", { name: "Menu Verifikator" }).getAttribute("aria-current")).toBe("page");
    expect(within(nav).getByRole("link", { name: "Beranda" }).getAttribute("aria-current")).toBeNull();
    // Menu aplikasi lain (Web Korporat) tidak ikut walau sub-perannya boleh.
    expect(within(nav).queryByRole("link", { name: "Menu Korporat" })).toBeNull();
    expect(screen.getByText("isi")).toBeDefined();
    expect(screen.getByText("admin@contoh.id")).toBeDefined();
    expect(screen.getByText("Verifikator")).toBeDefined();
  });

  test("negatif: sub-peran lain tidak melihat menu Verifikator; Pilih aplikasi (/) tanpa tab", () => {
    jalur.nilai = "/aplikasi/pasien";
    render(
      <KerangkaBackoffice profil={{ email: "k@contoh.id", subPeran: ["Keuangan"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    expect(screen.queryByRole("link", { name: "Menu Verifikator" })).toBeNull();
    expect(screen.getByRole("link", { name: "Beranda" })).toBeDefined();
    cleanup();
    jalur.nilai = "/";
    render(
      <KerangkaBackoffice profil={{ email: "k@contoh.id", subPeran: ["Verifikator"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    expect(within(screen.getByRole("navigation", { name: "Menu" })).queryAllByRole("link")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: /Ganti aplikasi/ })).toBeNull();
  });

  test("CR-063 pemilih aplikasi: hanya aplikasi yang dipegang + Semua aplikasi; Escape menutup dan fokus kembali", () => {
    jalur.nilai = "/uji";
    render(
      <KerangkaBackoffice profil={{ email: "v@contoh.id", subPeran: ["Verifikator"], aplikasi: ["patient_app", "corporate_web"] }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const tombol = screen.getByRole("button", { name: "Aplikasi: Aplikasi Pasien. Ganti aplikasi" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    const panel = document.getElementById(tombol.getAttribute("aria-controls") ?? "");
    if (panel === null) throw new Error("panel pemilih aplikasi tidak ditemukan");
    const tautan = within(panel).getAllByRole("link");
    expect(tautan.map((a) => a.getAttribute("href"))).toEqual(["/aplikasi/pasien", "/aplikasi/korporat", "/"]);
    expect(tautan[0]?.getAttribute("aria-current")).toBe("true");
    expect(within(panel).queryByText("Umum")).toBeNull();
    fireEvent.keyDown(tombol, { key: "Escape" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(tombol);
  });

  test("CR-063 negatif: halaman aplikasi yang tidak dipegang diganti pemberitahuan, isi halaman tidak dirender", () => {
    jalur.nilai = "/uji-korporat";
    render(
      <KerangkaBackoffice profil={{ email: "v@contoh.id", subPeran: ["Verifikator"], aplikasi: ["patient_app"] }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi rahasia</p>
      </KerangkaBackoffice>,
    );
    expect(screen.queryByText("isi rahasia")).toBeNull();
    expect(screen.getByRole("heading", { name: "Anda belum memiliki akses ke Web Korporat" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Ke pilihan aplikasi" }).getAttribute("href")).toBe("/");
    // Satu aplikasi: nama aplikasi statis, tanpa tombol ganti.
    expect(screen.queryByRole("button", { name: /Ganti aplikasi/ })).toBeNull();
  });

  test("angka di tab: nama aksesibel memuat jumlah; halaman penuh dengan has_more tampil 20+", async () => {
    jalur.nilai = "/verifikasi";
    const menu: readonly ItemNav[] = [{ href: "/verifikasi", label: "Verifikasi identitas", labelPendek: "Identitas", untuk: ["Verifikator"], aplikasi: "patient_app" }];
    render(
      <KerangkaBackoffice profil={{ email: "v@contoh.id", subPeran: ["Verifikator"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={menu} klienAntrean={klienUji(20, true)}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const tab = await screen.findByRole("link", { name: "Verifikasi identitas, 20+ menunggu" });
    expect(tab.querySelector(".bo-n")?.textContent).toBe("20+");
    expect(tab.querySelector(".bo-n")?.getAttribute("aria-hidden")).toBe("true");
    expect(tab.querySelector(".bo-tab__pendek")?.getAttribute("aria-hidden")).toBe("true");
  });

  test("negatif: antrean kosong tanpa angka; sub-peran tanpa antrean tidak memanggil API sama sekali", async () => {
    jalur.nilai = "/verifikasi";
    const menu: readonly ItemNav[] = [{ href: "/verifikasi", label: "Verifikasi identitas", untuk: ["Verifikator"], aplikasi: "patient_app" }];
    const k = klienUji(0);
    render(
      <KerangkaBackoffice profil={{ email: "v@contoh.id", subPeran: ["Verifikator"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={menu} klienAntrean={k}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    await waitFor(() => {
      expect(k.panggil).toContain("identitas");
    });
    expect(screen.getByRole("link", { name: "Verifikasi identitas" }).querySelector(".bo-n")).toBeNull();
    cleanup();
    const k2 = klienUji(5);
    render(
      <KerangkaBackoffice profil={{ email: "a@contoh.id", subPeran: ["Konten"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={MENU} klienAntrean={k2}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    expect(k2.panggil).toEqual([]);
    cleanup();
    // CR-063: Verifikator tanpa Aplikasi Pasien dan Web Korporat tidak memanggil antrean identitas/perusahaan.
    const k3 = klienUji(5);
    render(
      <KerangkaBackoffice profil={{ email: "v@contoh.id", subPeran: ["Verifikator"], aplikasi: ["partner_portal"] }} csrfToken="t" daftarMenu={MENU} klienAntrean={k3}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    await waitFor(() => {
      expect(k3.panggil).toContain("ringkasanAntrean");
    });
    expect(k3.panggil).not.toContain("identitas");
    expect(k3.panggil).not.toContain("perusahaan");
    expect(k3.panggil).not.toContain("pemulihan");
  });

  test("US-103 AC6: avatar + email = tautan Keamanan akun (/keamanan-akun); tanpa profil tanpa tautan", () => {
    const { unmount } = render(
      <KerangkaBackoffice profil={{ email: "a@contoh.id", subPeran: ["Auditor"], aplikasi: SEMUA }} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const tautan = screen.getByRole("link", { name: "Keamanan akun: a@contoh.id, Auditor" });
    expect(tautan.getAttribute("href")).toBe("/keamanan-akun");
    unmount();
    render(
      <KerangkaBackoffice profil={null} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    expect(screen.queryByRole("link", { name: /Keamanan akun/ })).toBeNull();
  });

  test("ikon cari hanya dekoratif (belum ada fitur cari): aria-hidden, bukan tombol", () => {
    const { container } = render(
      <KerangkaBackoffice profil={null} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    const ikon = container.querySelector(".bo-ikon-tombol");
    expect(ikon?.getAttribute("aria-hidden")).toBe("true");
    expect(ikon?.closest("button, a")).toBeNull();
    expect(screen.queryByRole("searchbox")).toBeNull();
  });
});

type ElemenDenganAnak = ReactElement<{ children?: ReactNode }>;

/** Render isi `<body>` tata letak akar (server component async) ke DOM uji, seperti di web korporat. */
async function dokumen(isi: ReactElement): Promise<Document> {
  const html = (await RootLayout({ children: isi })) as ElemenDenganAnak;
  expect(html.type).toBe("html");
  const body = html.props.children as ElemenDenganAnak;
  expect(body.type).toBe("body");
  render(<>{body.props.children}</>);
  return document;
}

/** Watermark dekoratif tunggal di latar: aria-hidden, tanpa elemen fokus, di luar `main` dan kerangka. */
function periksaWatermarkTunggal(doc: Document): void {
  const wm = doc.querySelectorAll("[data-watermark]");
  expect(wm).toHaveLength(1);
  const w = wm[0];
  if (w === undefined) throw new Error("watermark tidak ada");
  expect(w.getAttribute("aria-hidden")).toBe("true");
  expect(w.classList.contains("rs-watermark")).toBe(true);
  expect(w.querySelectorAll("a, button, input, [tabindex]")).toHaveLength(0);
  expect(w.closest("main")).toBeNull();
  expect(w.closest(".bo-app, .bo-status")).toBeNull();
}

const akarApp = join(dirname(fileURLToPath(import.meta.url)), "../app");
const bacaCss = () => readFileSync(join(akarApp, "backoffice.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

describe("watermark logo dan font judul (CR-055, owner Telegram 2026-12-08 05:50 UTC)", () => {
  test("tata letak akar memasang kelas font judul", async () => {
    const html = (await RootLayout({ children: <p>isi</p> })) as ReactElement<{ className?: string }>;
    expect(html.props.className).toBe("font-judul-uji");
  });

  test("halaman dengan kerangka: tepat satu watermark, di latar, bukan di dalam kerangka", async () => {
    const doc = await dokumen(
      <KerangkaBackoffice profil={null} csrfToken="t" daftarMenu={MENU} klienAntrean={klienUji()}>
        <p>isi</p>
      </KerangkaBackoffice>,
    );
    periksaWatermarkTunggal(doc);
    expect(doc.querySelector(".bo-app")).not.toBeNull();
  });

  test("halaman publik (akun nonaktif, sesi berakhir): tepat satu watermark dari tata letak akar", async () => {
    for (const halaman of [<AkunNonaktif key="a" />, <SesiBerakhir key="s" />]) {
      periksaWatermarkTunggal(await dokumen(halaman));
      cleanup();
    }
  });

  test("galat global (mengganti tata letak akar): watermark tetap ada, satu", () => {
    const html = renderToStaticMarkup(<GalatGlobal error={new Error("x")} reset={() => undefined} />);
    periksaWatermarkTunggal(new DOMParser().parseFromString(html, "text/html"));
  });

  test("CSS: watermark memakai ukuran dan opasitas dasar (tidak dilemahkan atau dipindah oleh backoffice)", () => {
    expect(bacaCss()).not.toMatch(/watermark/);
    const tokens = readFileSync(join(akarApp, "../../../packages/ui/src/tokens.css"), "utf8");
    expect(tokens).toContain("--watermark-opacity: 0.1;");
  });

  test("CSS: hanya token warna (tanpa heksadesimal atau rgb literal); fokus terlihat; reduced-motion dihormati", () => {
    const css = bacaCss();
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/\brgba?\(/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{[^}]*\.bo-titik::after \{ animation: none; \}/);
    expect(css).toMatch(/--focus-ring:/);
  });

  test("font judul Instrument Sans disajikan lokal (next/font/local, SRC-1000) beserta lisensi OFL; tanpa font jarak jauh", () => {
    const font = readFileSync(join(akarApp, "font.ts"), "utf8");
    expect(font).toContain('src: "./fonts/InstrumentSans-wght.woff2"');
    expect(font).not.toMatch(/https?:\/\//);
    expect(readFileSync(join(akarApp, "fonts/InstrumentSans-wght.woff2")).subarray(0, 4).toString("latin1")).toBe("wOF2");
    expect(readFileSync(join(akarApp, "fonts/OFL-InstrumentSans.txt"), "utf8")).toContain("SIL Open Font License, Version 1.1");
  });
});

describe("layar akses ditolak, akun nonaktif, galat", () => {
  test("akses ditolak: pesan tidak membocorkan keberadaan data, ada kode referensi dan jalan keluar", () => {
    render(<DataTidakDitemukan kode="0193a5e6-7f00-7abc-8def-0123456789ab" />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Data tidak ditemukan");
    expect(screen.getByText("Kode referensi: 0193a5e6-7f00-7abc-8def-0123456789ab")).toBeDefined();
    expect(screen.getByRole("link", { name: "Kembali ke beranda" }).getAttribute("href")).toBe("/");
    expect(document.body.textContent).not.toMatch(/tidak berhak|izin|forbidden|403/i);
  });

  test("akun nonaktif (C01, KU-10): peringatan dan arahan menghubungi admin", () => {
    render(<AkunNonaktif />);
    expect(screen.getByRole("status").textContent).toContain("Akun nonaktif");
    expect(screen.getByText("Hubungi admin Ruang Sehat.")).toBeDefined();
  });

  test("sesi berakhir (TD-89(a)): pesan 401, masuk lagi hanya lewat tautan, tanpa formulir atau login otomatis", () => {
    // trace: TD-89(a), KEPUTUSAN-621 (401 dari /me mengakhiri sesi BFF; tanpa putaran pengalihan)
    render(<SesiBerakhir />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Sesi berakhir");
    expect(screen.getByText("Sesi Anda berakhir. Masuk lagi untuk melanjutkan.")).toBeDefined();
    expect(screen.getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe("/auth/login");
    expect(document.querySelector("form, meta[http-equiv], script")).toBeNull();
  });

  test("masuk gagal: pesan umum, ajakan masuk lagi, tanpa tautan ke akun nonaktif", async () => {
    render(await MasukGagal({ searchParams: Promise.resolve({ auth_error: "failed" }) }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Masuk tidak berhasil");
    expect(screen.getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe("/auth/login");
    expect(screen.queryByRole("link", { name: /nonaktif/i })).toBeNull();
  });

  test("galat server: kode referensi dari digest; pesan galat internal tidak tampil", () => {
    const galat = Object.assign(new Error("connection refused 10.0.0.5 tabel patients"), { digest: "1234567890" });
    render(<Galat error={galat} reset={() => undefined} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Terjadi kesalahan");
    expect(screen.getByText("Kode referensi: 1234567890")).toBeDefined();
    expect(screen.getByRole("button", { name: "Coba lagi" })).toBeDefined();
    expect(document.body.textContent).not.toMatch(/10\.0\.0\.5|patients|refused/);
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

describe("unggah berkas memakai komponen design system (TD-821)", () => {
  test("tidak ada input file bawaan peramban di layar Back Office; semuanya lewat FileInput @rs/ui", () => {
    const akarSrc = join(akarApp, "..");
    const telanjang: string[] = [];
    const pemakai: string[] = [];
    for (const rel of readdirSync(akarSrc, { recursive: true, encoding: "utf8" })) {
      if (!rel.endsWith(".tsx") || rel.includes(".test.")) continue;
      const isi = readFileSync(join(akarSrc, rel), "utf8");
      if (/type=\{?["'`]file/.test(isi)) telanjang.push(rel);
      if (/<FileInput\b/.test(isi)) pemakai.push(rel);
    }
    expect(telanjang).toEqual([]);
    // Delapan berkas layar unggah per 2026-12-20 (TD-821); bertambah bila ada layar unggah baru.
    expect(pemakai.length).toBeGreaterThanOrEqual(8);
  });
});
