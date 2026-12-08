import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import { buatKlienProfil, type KlienProfil, type ProfilPerusahaan as Profil } from "../../lib/profil/klien.ts";
import { hitungDokumenTersimpan, labelAsal, labelStatusPerusahaan, tampilNpwpTersamar } from "../../lib/profil/model.ts";
import { ProfilPerusahaan } from "./ProfilPerusahaan.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

/** Data sintetis. */
const profil = (o: Partial<Profil> = {}): Profil => ({
  legal_name: "PT Sinar Contoh Nusantara",
  nib: "9120000000001",
  npwp_masked: "************0002",
  office_address: "Jl. Contoh Raya No. 1, Jakarta Selatan",
  office_phone: "0215550100",
  status: "active",
  registration_origin: "self_registered",
  submitted_at: "2026-11-18T03:00:00Z",
  active_since: "2026-11-20T03:00:00Z",
  documents: [
    { kind: "nib", uploaded_at: "2026-11-18T02:10:00Z" },
    { kind: "npwp", uploaded_at: "2026-11-18T02:20:00Z" },
    { kind: "authority_proof", uploaded_at: null },
  ],
  hr_active_count: 3,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string) => Promise.resolve(galat(status, amplopGalat(kode)));
const klien = (profil: KlienProfil["profil"]): KlienProfil => ({ profil });

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien profil perusahaan", () => {
  test("label status, asal, NPWP tersamar, dan hitungan dokumen; nilai tak dikenal tampil netral", () => {
    expect(labelStatusPerusahaan("active")).toEqual({ label: "Aktif", tone: "success" });
    expect(labelStatusPerusahaan("rejected").label).toBe("Ditolak");
    expect(labelStatusPerusahaan("dibekukan")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(labelAsal("created_by_admin")).toBe("Didaftarkan oleh tim Ruang Sehat");
    expect(labelAsal("impor")).toBe("Tidak diketahui");
    expect(tampilNpwpTersamar("************0002")).toBe("•••• 0002");
    // Bentuk lain tidak diubah (tidak menebak format).
    expect(tampilNpwpTersamar("0002")).toBe("0002");
    expect(hitungDokumenTersimpan(profil().documents)).toBe(2);
  });

  test("klien memanggil BFF dengan token CSRF dan membaca data envelope", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      return json(200, amplop(profil()));
    });
    const h = await buatKlienProfil("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" }).profil();
    expect(h.ok && h.data).toEqual(profil());
    expect(dipanggil).toEqual(["GET /bff/v1/corporate/company-profile csrf=c"]);
  });

  test("negatif: 401, 503, dan galat jaringan menjadi galat terkendali", async () => {
    const opsi = (f: () => Promise<Response>) => ({ fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(await buatKlienProfil("c", opsi(() => json(401, amplopGalat(RC.akunNonaktif)))).profil()).toMatchObject({
      ok: false,
      status: 401,
      kode: RC.akunNonaktif,
    });
    expect(await buatKlienProfil("c", opsi(() => json(503, amplopGalat("5030000")))).profil()).toMatchObject({ ok: false, status: 503 });
    expect(await buatKlienProfil("c", opsi(() => Promise.reject(new Error("jaringan")))).profil()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("halaman Profil perusahaan", () => {
  test("perusahaan Aktif: data, NPWP tersamar, status, dokumen, dan Tim HR; tanpa tombol ubah atau unduh", async () => {
    const { container } = render(<ProfilPerusahaan csrfToken="c" klien={klien(() => ok(profil()))} />, dalamMain);
    expect(screen.getByRole("heading", { level: 1, name: "Profil perusahaan" })).toBeDefined();
    const data = await screen.findByRole("region", { name: "Data perusahaan" });
    expect(within(data).getByText("PT Sinar Contoh Nusantara")).toBeDefined();
    expect(within(data).getByText("9120000000001")).toBeDefined();
    expect(within(data).getByText("•••• 0002")).toBeDefined();
    expect(within(data).getByText("Tersamar, berakhiran 0002")).toBeDefined();
    expect(within(data).getByText("Jl. Contoh Raya No. 1, Jakarta Selatan")).toBeDefined();
    const status = screen.getByRole("region", { name: "Status perusahaan" });
    expect(within(status).getByText("Aktif")).toBeDefined();
    expect(within(status).getByText("20 Nov 2026, 10.00 WIB")).toBeDefined();
    expect(within(status).getByText("Didaftarkan sendiri oleh HR perusahaan")).toBeDefined();
    const dok = screen.getByRole("list", { name: "Dokumen verifikasi perusahaan" });
    const butir = within(dok).getAllByRole("listitem");
    expect(butir.map((b) => b.textContent)).toEqual([
      "Dokumen NIBDiunggah 18 Nov 2026, 09.10 WIB",
      "Dokumen NPWPDiunggah 18 Nov 2026, 09.20 WIB",
      "Bukti kewenangan pendaftarTidak tersimpan",
    ]);
    expect(screen.getByText("2 dari 3 dokumen tersimpan.")).toBeDefined();
    const tim = screen.getByRole("region", { name: "Tim HR" });
    expect(within(tim).getByText("3")).toBeDefined();
    expect(within(tim).getByRole("link", { name: "Kelola Tim HR" }).getAttribute("href")).toBe("/kelola-hr");
    // Hanya baca: tidak ada tombol, tidak ada tautan unduh, tidak ada alert belum aktif.
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(container.textContent).not.toMatch(/Unduh|Ubah data/);
    expect(screen.queryByText("Perusahaan Anda belum aktif")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("perusahaan Menunggu verifikasi: profil tetap tampil, arahan ke Status verifikasi, tanpa tautan Kelola Tim HR", async () => {
    const p = profil({
      status: "pending_verification",
      active_since: null,
      documents: [
        { kind: "nib", uploaded_at: null },
        { kind: "npwp", uploaded_at: null },
        { kind: "authority_proof", uploaded_at: null },
      ],
      hr_active_count: 1,
    });
    const { container } = render(<ProfilPerusahaan csrfToken="c" klien={klien(() => ok(p))} />, dalamMain);
    expect(await screen.findByText("Perusahaan Anda belum aktif")).toBeDefined();
    expect(screen.getByRole("link", { name: "Lihat status verifikasi" }).getAttribute("href")).toBe("/verifikasi");
    const status = screen.getByRole("region", { name: "Status perusahaan" });
    expect(within(status).getByText("Menunggu verifikasi")).toBeDefined();
    expect(within(status).getByText("Belum aktif")).toBeDefined();
    expect(screen.getByText("Belum ada dokumen verifikasi yang tersimpan di Ruang Sehat.")).toBeDefined();
    expect(screen.queryByRole("link", { name: "Kelola Tim HR" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("perusahaan Aktif tanpa waktu aktif tercatat: 'Tidak tercatat', bukan tanggal tebakan", async () => {
    render(<ProfilPerusahaan csrfToken="c" klien={klien(() => ok(profil({ active_since: null })))} />, dalamMain);
    const status = await screen.findByRole("region", { name: "Status perusahaan" });
    expect(within(status).getByText("Tidak tercatat")).toBeDefined();
  });

  test("negatif: 401 akun nonaktif tampil sebagai layar akun nonaktif, tanpa data", async () => {
    render(<ProfilPerusahaan csrfToken="c" klien={klien(() => gagal(401, RC.akunNonaktif))} />, dalamMain);
    expect(await screen.findByRole("heading", { name: "Akun nonaktif" })).toBeDefined();
    expect(screen.queryByRole("region", { name: "Data perusahaan" })).toBeNull();
  });

  test("negatif: 401 sesi berakhir mengalihkan ke login", async () => {
    const arahkan = vi.fn();
    render(<ProfilPerusahaan csrfToken="c" klien={klien(() => gagal(401, RC.belumLogin))} arahkan={arahkan} />, dalamMain);
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/auth/login");
    });
  });

  test("negatif: 503 tampil sebagai pesan galat tanpa data", async () => {
    render(<ProfilPerusahaan csrfToken="c" klien={klien(() => gagal(503, "5030000"))} />, dalamMain);
    expect(await screen.findByText("Profil perusahaan tidak dapat dimuat")).toBeDefined();
    expect(screen.queryByRole("region", { name: "Data perusahaan" })).toBeNull();
  });
});
