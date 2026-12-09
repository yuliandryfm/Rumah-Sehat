import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import { buatKlienProfil, galatPengajuan, type KlienProfil, type ProfilPerusahaan as Profil } from "../../lib/profil/klien.ts";
import {
  daftarPerubahan,
  hitungDokumenTersimpan,
  labelAsal,
  labelStatusPengajuan,
  labelStatusPerusahaan,
  pengajuanTerbuka,
  periksaPengajuan,
  tampilNpwpTersamar,
} from "../../lib/profil/model.ts";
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
  legal_change_request: null,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string) => Promise.resolve(galat(status, amplopGalat(kode)));
const klien = (
  profil: KlienProfil["profil"],
  ubahKontak: KlienProfil["ubahKontak"] = () => Promise.resolve(galat(500, {})),
  ajukanPerubahan: KlienProfil["ajukanPerubahan"] = () => Promise.resolve(galatPengajuan(500, {})),
): KlienProfil => ({
  profil,
  ubahKontak,
  ajukanPerubahan,
});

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
  test("perusahaan Aktif, HR biasa: data, NPWP tersamar, status, dokumen, dan Tim HR; tanpa tombol ubah atau unduh", async () => {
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

describe("ubah kontak kantor (CR-054 P2, Super Admin HR)", () => {
  test("Super Admin: hanya field yang berubah dikirim, tampilan diperbarui, pesan invoice lama tidak berubah", async () => {
    const ubahKontak = vi.fn((isi: { office_address?: string | null; office_phone?: string | null }) =>
      ok({ office_address: isi.office_address ?? "Jl. Contoh Raya No. 1, Jakarta Selatan", office_phone: isi.office_phone ?? "0215550100" }),
    );
    const { container } = render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil()), ubahKontak)} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah kontak kantor" }));
    const form = await screen.findByRole("form", { name: "Ubah kontak kantor" });
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(within(form).getByLabelText("Telepon kantor"), { target: { value: " 0215550199 " } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText("Kontak kantor diperbarui")).toBeDefined();
    expect(ubahKontak).toHaveBeenCalledWith({ office_phone: "0215550199" });
    const data = screen.getByRole("region", { name: "Data perusahaan" });
    expect(within(data).getByText("0215550199")).toBeDefined();
    expect(screen.getByText(/Invoice yang sudah terbit tidak\s+berubah/)).toBeDefined();
    expect(screen.queryByRole("form")).toBeNull();
  });

  test("validasi klien: kosong ditolak; tanpa perubahan tidak memanggil API", async () => {
    const ubahKontak = vi.fn();
    render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil()), ubahKontak)} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah kontak kantor" }));
    const form = await screen.findByRole("form", { name: "Ubah kontak kantor" });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan" }));
    expect(await within(form).findByText("Tidak ada perubahan untuk disimpan.")).toBeDefined();
    fireEvent.change(within(form).getByLabelText("Alamat kantor"), { target: { value: "   " } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan" }));
    await waitFor(() => { expect(within(form).getByLabelText("Alamat kantor").getAttribute("aria-invalid")).toBe("true"); });
    expect(ubahKontak).not.toHaveBeenCalled();
  });

  test("negatif: 403 (bukan Super Admin) dan 422 dari server → pesan terkendali, data lama tetap", async () => {
    for (const [status, teks] of [
      [403, "Hanya Super Admin HR perusahaan Aktif"],
      [422, "alamat kantor 1-500 karakter"],
    ] as const) {
      const api = buatKlienProfil("c", {
        basis: "http://bff.invalid/bff",
        fetch: ((r: Request) => (r.method === "GET" ? json(200, amplop(profil())) : json(status, amplopGalat(status === 403 ? RC.tidakDiizinkan : RC.dataTidakValid)))) as unknown as typeof fetch,
      });
      render(<ProfilPerusahaan csrfToken="c" superAdmin klien={api} />, dalamMain);
      fireEvent.click(await screen.findByRole("button", { name: "Ubah kontak kantor" }));
      const form = await screen.findByRole("form", { name: "Ubah kontak kantor" });
      fireEvent.change(within(form).getByLabelText("Alamat kantor"), { target: { value: "Jl. Baru No. 9" } });
      fireEvent.click(within(form).getByRole("button", { name: "Simpan" }));
      expect((await within(form).findByRole("alert")).textContent).toContain(teks);
      expect(screen.queryByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeNull();
      cleanup();
    }
  });

  test("klien: PATCH /bff/v1/corporate/company-profile/contact dengan CSRF dan body field yang berubah", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      dipanggil.push(`${r.method} ${new URL(r.url).pathname} csrf=${r.headers.get("x-csrf-token") ?? "-"} ${await r.clone().text()}`);
      return json(200, amplop({ office_address: "A", office_phone: "021" }));
    });
    const h = await buatKlienProfil("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" }).ubahKontak({ office_phone: "021" });
    expect(h).toEqual({ ok: true, data: { office_address: "A", office_phone: "021" } });
    expect(dipanggil).toEqual(['PATCH /bff/v1/corporate/company-profile/contact csrf=c {"office_phone":"021"}']);
  });

  test("perusahaan belum Aktif atau HR biasa: tidak ada tombol ubah", async () => {
    render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil({ status: "pending_verification", active_since: null })))} />, dalamMain);
    await screen.findByText("Perusahaan Anda belum aktif");
    expect(screen.queryByRole("button", { name: "Ubah kontak kantor" })).toBeNull();
    cleanup();
    render(<ProfilPerusahaan csrfToken="c" superAdmin={false} klien={klien(() => ok(profil()))} />, dalamMain);
    await screen.findByRole("region", { name: "Data perusahaan" });
    expect(screen.queryByRole("button", { name: "Ubah kontak kantor" })).toBeNull();
    expect(screen.getByText(/Alamat dan telepon kantor diubah oleh Super Admin HR/)).toBeDefined();
  });
});

describe("pengajuan perubahan nama, NIB, atau NPWP (CR-054 P2 Bagian B)", () => {
  const pengajuan = (o: Partial<NonNullable<Profil["legal_change_request"]>> = {}): NonNullable<Profil["legal_change_request"]> => ({
    legal_change_request_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
    status: "pending",
    submitted_at: "2026-12-09T02:00:00Z",
    decided_at: null,
    rejection_reason: null,
    new_legal_name: "PT Sinar Contoh Sejahtera",
    new_nib: null,
    new_npwp_masked: "************0099",
    documents: ["npwp"],
    ...o,
  });
  const berkas = (nama: string, jenis = "image/jpeg", ukuran = 1024) => new File([new Uint8Array(ukuran)], nama, { type: jenis });

  test("model: label status, daftar perubahan (NPWP tersamar), pemeriksaan isian", () => {
    expect(labelStatusPengajuan("pending").label).toBe("Sedang diperiksa");
    expect(labelStatusPengajuan("approved").tone).toBe("success");
    expect(labelStatusPengajuan("lain")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(daftarPerubahan(pengajuan())).toEqual([
      { label: "Nama badan usaha", nilai: "PT Sinar Contoh Sejahtera", angka: false },
      { label: "NPWP", nilai: "•••• 0099", angka: true },
    ]);
    expect(pengajuanTerbuka(profil({ legal_change_request: pengajuan() }))).toBe(true);
    expect(pengajuanTerbuka(profil({ legal_change_request: pengajuan({ status: "rejected" }) }))).toBe(false);
    expect(periksaPengajuan({ nama: "PT A", nib: "9120000000001", npwp: "", jumlahDokumen: 1 })).toEqual({});
    expect(periksaPengajuan({ nama: "PT A", nib: "9120000000001", npwp: "0000.0000.0000.0099", jumlahDokumen: 1 })).toEqual({});
    expect(Object.keys(periksaPengajuan({ nama: " ", nib: "123", npwp: "12", jumlahDokumen: 0 })).sort()).toEqual([
      "documents",
      "legal_name",
      "nib",
      "npwp",
    ]);
  });

  test("HR biasa melihat status pengajuan yang sedang diperiksa; data lama tetap tampil, tanpa tombol", async () => {
    const p = profil({ legal_change_request: pengajuan() });
    const { container } = render(<ProfilPerusahaan csrfToken="c" superAdmin={false} klien={klien(() => ok(p))} />, dalamMain);
    const status = await screen.findByRole("region", { name: "Pengajuan perubahan data" });
    expect(within(status).getByText("Sedang diperiksa")).toBeDefined();
    expect(within(status).getByText(/data di atas tetap berlaku dan perusahaan Anda tetap Aktif/)).toBeDefined();
    expect(within(status).getByText("PT Sinar Contoh Sejahtera")).toBeDefined();
    expect(within(status).getByText("•••• 0099")).toBeDefined();
    expect(screen.getByText("PT Sinar Contoh Nusantara")).toBeDefined();
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("ditolak: alasan berlabel (bukan kode); Super Admin dapat mengajukan lagi", async () => {
    const p = profil({
      legal_change_request: pengajuan({ status: "rejected", rejection_reason: "company_data_mismatch", decided_at: "2026-12-09T05:00:00Z" }),
    });
    render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(p))} />, dalamMain);
    const status = await screen.findByRole("region", { name: "Pengajuan perubahan data" });
    expect(within(status).getByText(/Data perusahaan tidak sesuai dengan dokumen/)).toBeDefined();
    expect(status.textContent).not.toContain("company_data_mismatch");
    expect(screen.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toBeDefined();
  });

  test("Super Admin dengan pengajuan terbuka: tombol ajukan tidak tampil", async () => {
    render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil({ legal_change_request: pengajuan() })))} />, dalamMain);
    await screen.findByRole("region", { name: "Pengajuan perubahan data" });
    expect(screen.queryByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toBeNull();
    expect(screen.getByRole("button", { name: "Ubah kontak kantor" })).toBeDefined();
  });

  test("Super Admin mengajukan: hanya field berubah + dokumen dikirim, status tampil", async () => {
    const ajukan = vi.fn((isi: Parameters<KlienProfil["ajukanPerubahan"]>[0]) =>
      ok(pengajuan({ new_legal_name: isi.legal_name ?? null, new_npwp_masked: "************0099", documents: ["npwp"] })),
    );
    const { container } = render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil()), undefined, ajukan)} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" }));
    const form = await screen.findByRole("form", { name: "Ajukan perubahan data perusahaan" });
    expect(await pelanggaranA11y(container)).toEqual([]);
    // Tanpa dokumen: ditolak di klien.
    fireEvent.click(within(form).getByRole("button", { name: "Kirim pengajuan" }));
    expect(await within(form).findByText("Lampirkan minimal satu dokumen pendukung.")).toBeDefined();
    fireEvent.change(within(form).getByLabelText("Nama badan usaha"), { target: { value: " PT Sinar Contoh Sejahtera " } });
    fireEvent.change(within(form).getByLabelText("NPWP baru (opsional)"), { target: { value: "0000.0000.0000.0099" } });
    const f = berkas("npwp-baru.jpg");
    fireEvent.change(within(form).getByLabelText("Dokumen NPWP"), { target: { files: [f] } });
    fireEvent.click(within(form).getByRole("button", { name: "Kirim pengajuan" }));
    expect(await screen.findByText("Pengajuan terkirim")).toBeDefined();
    expect(ajukan).toHaveBeenCalledWith({
      legal_name: "PT Sinar Contoh Sejahtera",
      npwp: "0000000000000099",
      dokumen: [{ jenis: "npwp", berkas: f }],
    });
    expect(await screen.findByRole("region", { name: "Pengajuan perubahan data" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toBeNull();
  });

  test("negatif: berkas jenis tidak didukung ditolak di klien; 409 pengajuan terbuka → pesan terkendali", async () => {
    const ajukan = vi.fn(() => Promise.resolve(galatPengajuan(409, amplopGalat(RC.pengajuanDataLegalTerbuka))));
    render(<ProfilPerusahaan csrfToken="c" superAdmin klien={klien(() => ok(profil()), undefined, ajukan)} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" }));
    const form = await screen.findByRole("form", { name: "Ajukan perubahan data perusahaan" });
    fireEvent.change(within(form).getByLabelText("Dokumen NIB"), { target: { files: [berkas("a.gif", "image/gif")] } });
    expect(await within(form).findByText(/Jenis berkas tidak didukung/)).toBeDefined();
    fireEvent.change(within(form).getByLabelText("NIB"), { target: { value: "9120000000777" } });
    fireEvent.change(within(form).getByLabelText("Dokumen NIB"), { target: { files: [berkas("nib.png", "image/png")] } });
    fireEvent.click(within(form).getByRole("button", { name: "Kirim pengajuan" }));
    expect(await within(form).findByText(/Masih ada pengajuan perubahan data yang sedang diperiksa/)).toBeDefined();
    expect(ajukan).toHaveBeenCalledTimes(1);
  });

  test("klien: slot → unggah langsung tanpa cookie → pengajuan dengan ID slot", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const path = new URL(r.url).pathname;
      dipanggil.push(`${r.method} ${path} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      if (path.endsWith("legal-change-upload-slots")) {
        return json(
          201,
          amplop({
            upload_slot_id: "slot-1",
            method: "post",
            url: "https://storage.invalid/up",
            fields: [{ name: "key", value: "k" }],
            headers: [],
            expires_at: "2026-12-09T03:00:00Z",
            max_size_bytes: 5242880,
          }),
        );
      }
      const badan = (await r.clone().json()) as Record<string, unknown>;
      expect(badan).toEqual({ nib: "9120000000777", documents: [{ document_kind: "nib", upload_slot_id: "slot-1" }] });
      return json(201, amplop(pengajuan({ new_nib: "9120000000777", new_legal_name: null, new_npwp_masked: null })));
    });
    const unggah = vi.fn((_url: string | URL | Request, init?: RequestInit) => {
      expect(init?.credentials).toBe("omit");
      expect(init?.referrerPolicy).toBe("no-referrer");
      return Promise.resolve(new Response(null, { status: 204 }));
    });
    const h = await buatKlienProfil("c", {
      fetch: f as unknown as typeof fetch,
      fetchUnggah: unggah as unknown as typeof fetch,
      basis: "http://bff.invalid/bff",
    }).ajukanPerubahan({ nib: "9120000000777", dokumen: [{ jenis: "nib", berkas: berkas("nib.jpg") }] });
    expect(h.ok).toBe(true);
    expect(unggah).toHaveBeenCalledTimes(1);
    expect(dipanggil).toEqual([
      "POST /bff/v1/corporate/company-profile/legal-change-upload-slots csrf=c",
      "POST /bff/v1/corporate/company-profile/legal-change-requests csrf=c",
    ]);
  });

  test("klien negatif: storage menolak → status 0 tanpa pengajuan; 422 no_change → pesan jelas", async () => {
    const f = vi.fn((r: Request) =>
      new URL(r.url).pathname.endsWith("legal-change-upload-slots")
        ? json(
            201,
            amplop({ upload_slot_id: "s", method: "post", url: "https://storage.invalid/up", fields: [], headers: [], expires_at: "2026-12-09T03:00:00Z", max_size_bytes: 1 }),
          )
        : json(422, { metadata: { rc: RC.dataTidakValid, message: "x", errors: [{ field: "$", code: "no_change", message: "sama" }] }, data: {} }),
    );
    const opsi = (status: number) => ({
      fetch: f as unknown as typeof fetch,
      fetchUnggah: (() => Promise.resolve(new Response(null, { status }))) as unknown as typeof fetch,
      basis: "http://bff.invalid/bff",
    });
    const tolak = await buatKlienProfil("c", opsi(403)).ajukanPerubahan({ nib: "9120000000777", dokumen: [{ jenis: "nib", berkas: berkas("a.jpg") }] });
    expect(tolak).toMatchObject({ ok: false, status: 0 });
    expect(f).toHaveBeenCalledTimes(1);
    const sama = await buatKlienProfil("c", opsi(204)).ajukanPerubahan({ nib: "9120000000777", dokumen: [{ jenis: "nib", berkas: berkas("a.jpg") }] });
    expect(sama).toMatchObject({ ok: false, status: 422 });
    expect(!sama.ok && sama.pesan).toContain("sama dengan data tersimpan");
  });
});
