import { cleanup, render, screen, within } from "@testing-library/react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, test, vi } from "vitest";
import AkunNonaktif from "../app/(publik)/akun-nonaktif/page.tsx";
import MasukGagal from "../app/(publik)/masuk-gagal/page.tsx";
import Galat from "../app/error.tsx";
import GalatGlobal from "../app/global-error.tsx";
import { DataTidakDitemukan } from "./DataTidakDitemukan.tsx";
import { NavSamping } from "./NavSamping.tsx";
import { CATATAN_PRIVASI, KerangkaKorporat, inisial } from "./KerangkaKorporat.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));

afterEach(() => {
  cleanup();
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

  test("lima menu berurutan (CR-039), semuanya tautan (Peserta aktif sejak CR-051 P2); halaman aktif ditandai", () => {
    render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const nav = screen.getByRole("navigation", { name: "Menu" });
    // Urutan DOM = urutan menu: Beranda, Pesanan, Peserta, Tagihan, Tim HR.
    expect([...nav.children].map((e) => e.textContent)).toEqual(["Beranda", "Pesanan", "Peserta", "Tagihan", "Tim HR"]);
    expect(within(nav).getAllByRole("link").map((a) => a.textContent)).toEqual(["Beranda", "Pesanan", "Peserta", "Tagihan", "Tim HR"]);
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

  test("watermark logo: satu, dekoratif, di luar main, tanpa elemen fokus", () => {
    const { container } = render(
      <KerangkaKorporat csrfToken="t">
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const wm = container.querySelectorAll("[data-watermark]");
    expect(wm).toHaveLength(1);
    expect(wm[0]?.getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByRole("main").contains(wm[0] ?? null)).toBe(false);
    expect(wm[0]?.querySelectorAll("a, button, input, [tabindex]")).toHaveLength(0);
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
