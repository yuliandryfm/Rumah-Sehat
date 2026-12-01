import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/kelola-admin/page.tsx";
import { buatKlienAdmin, galatAdmin, type KlienAdmin } from "../../lib/admin/klien.ts";
import { periksaPerubahan, perluNik, type AkunAdmin } from "../../lib/admin/model.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { PanelKelolaAdmin } from "./PanelKelolaAdmin.tsx";

const ID_SAYA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01";
const ID_STAF = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02";
const ID_NONAKTIF = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03";
const NIK_SINTETIS = "9900000000000007";

const akun = (o: Partial<AkunAdmin> = {}): AkunAdmin => ({
  account_id: ID_STAF,
  email: "staf@ruangsehat.example",
  full_name: "Staf Sintetis",
  status: "active",
  sub_roles: ["content"],
  is_self: false,
  ...o,
});

const DAFTAR: readonly AkunAdmin[] = [
  akun({ account_id: ID_SAYA, full_name: "Super Sintetis", sub_roles: ["super_admin"], is_self: true }),
  akun(),
  akun({ account_id: ID_NONAKTIF, full_name: "Lama Sintetis", status: "inactive", sub_roles: ["finance"] }),
];

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatAdmin(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienAdmin> = {}): KlienAdmin {
  return {
    daftar: () => ok(DAFTAR),
    ubahSubPeran: () => ok({ granted: ["finance" as const], revoked: ["content" as const] }),
    ...o,
  };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

const baris = (nama: string) => screen.getByText(new RegExp(nama)).closest("tr") as HTMLElement;

describe("daftar admin", () => {
  // trace: US-208 (daftar akun admin Super Admin)
  test("menampilkan nama, email, status, dan sub-peran; akun sendiri dan nonaktif tanpa tombol ubah", async () => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("Staf Sintetis")).toBeTruthy();
    const staf = baris("Staf Sintetis");
    expect(within(staf).getByText("staf@ruangsehat.example")).toBeTruthy();
    expect(within(staf).getByText(/Aktif/)).toBeTruthy();
    expect(within(staf).getByText("Konten")).toBeTruthy();
    expect(within(staf).getByRole("button", { name: "Ubah sub-peran Staf Sintetis" })).toBeTruthy();
    const saya = baris("Super Sintetis");
    expect(within(saya).getByText("Super Admin")).toBeTruthy();
    expect(within(saya).getByText("Akun Anda")).toBeTruthy();
    expect(within(saya).queryByRole("button")).toBeNull();
    expect(within(baris("Lama Sintetis")).queryByRole("button")).toBeNull();
  });

  // trace: US-208 (Super Admin saja): API 403 -> tanpa data
  test("403 dari API menampilkan layar tanpa akses dan tidak ada daftar", async () => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ daftar: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("galat lain dapat dicoba lagi; penolakan CSRF 403 bukan layar tanpa akses", async () => {
    const daftar = vi
      .fn()
      .mockImplementationOnce(() => gagal(503))
      .mockImplementationOnce(() => ok(DAFTAR));
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ daftar })} />);
    expect(await screen.findByText("Daftar admin tidak dapat dimuat")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Coba lagi" }));
    expect(await screen.findByText("Staf Sintetis")).toBeTruthy();
    cleanup();
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ daftar: () => gagal(403, RC.csrfDitolak) })} />);
    expect(await screen.findByText("Daftar admin tidak dapat dimuat")).toBeTruthy();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });
});

describe("ubah sub-peran", () => {
  const buka = async (klien: KlienAdmin) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klien} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Ubah sub-peran Staf Sintetis" }));
    return screen.getByRole("form", { name: "Ubah sub-peran Staf Sintetis" });
  };

  // trace: US-208 AC1 (pilih satu atau lebih sub-peran)
  test("mengirim seluruh sub-peran terpilih tanpa NIK, lalu menampilkan pesan dan memuat ulang", async () => {
    const ubahSubPeran = vi.fn(() => ok({ granted: ["finance" as const], revoked: ["content" as const] }));
    const daftar = vi.fn(() => ok(DAFTAR));
    const f = await buka(klienUji({ ubahSubPeran, daftar }));
    fireEvent.click(within(f).getByLabelText("Konten"));
    fireEvent.click(within(f).getByLabelText("Keuangan"));
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText("Sub-peran Staf Sintetis diperbarui.")).toBeTruthy();
    expect(ubahSubPeran).toHaveBeenCalledWith(ID_STAF, ["finance"], undefined);
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("form")).toBeNull();
  });

  // trace: US-208 AC6 (pemisahan tugas Auditor)
  test("Auditor digabung sub-peran lain ditolak di layar tanpa memanggil API", async () => {
    const ubahSubPeran = vi.fn(() => ok({ granted: [], revoked: [] }));
    const f = await buka(klienUji({ ubahSubPeran }));
    fireEvent.click(within(f).getByLabelText("Auditor"));
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText(/Pemisahan tugas/)).toBeTruthy();
    expect(ubahSubPeran).not.toHaveBeenCalled();
  });

  test("tanpa sub-peran dan tanpa perubahan ditolak di layar", async () => {
    const ubahSubPeran = vi.fn(() => ok({ granted: [], revoked: [] }));
    const f = await buka(klienUji({ ubahSubPeran }));
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText("Sub-peran sama dengan yang sudah dipegang.")).toBeTruthy();
    fireEvent.click(within(f).getByLabelText("Konten"));
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText("Pilih minimal satu sub-peran.")).toBeTruthy();
    expect(ubahSubPeran).not.toHaveBeenCalled();
  });

  // trace: US-201 AC8 (NIK staf Verifikator)
  test("Verifikator baru meminta NIK 16 digit; NIK dikirim sekali, dikosongkan, dan tidak ditampilkan", async () => {
    const ubahSubPeran = vi.fn(() => ok({ granted: ["verifier" as const], revoked: [] }));
    const f = await buka(klienUji({ ubahSubPeran }));
    expect(within(f).queryByLabelText(/NIK staf/)).toBeNull();
    fireEvent.click(within(f).getByLabelText("Verifikator"));
    const isian = within(f).getByLabelText<HTMLInputElement>(/NIK staf/);
    expect(isian.type).toBe("password");
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText("NIK staf harus 16 digit angka.")).toBeTruthy();
    expect(ubahSubPeran).not.toHaveBeenCalled();
    fireEvent.change(isian, { target: { value: NIK_SINTETIS } });
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    await waitFor(() => {
      expect(ubahSubPeran).toHaveBeenCalledWith(ID_STAF, ["content", "verifier"], NIK_SINTETIS);
    });
    expect(document.body.textContent).not.toContain(NIK_SINTETIS);
    for (const s of Object.values(konsol)) expect(JSON.stringify(s.mock.calls)).not.toContain(NIK_SINTETIS);
  });

  // trace: US-208 AC2, AC3, AC7 (pesan per kode)
  test.each([
    [RC.aksiAkunSendiri, /akun Anda sendiri/],
    [RC.superAdminTerakhir, /Super Admin aktif terakhir/],
    [RC.auditorTerakhir, /Auditor aktif terakhir/],
  ])("galat 409 %s tampil dengan pesan aturannya dan form tetap terbuka", async (kode, pola) => {
    const f = await buka(klienUji({ ubahSubPeran: () => gagal(409, kode) }));
    fireEvent.click(within(f).getByLabelText("Keuangan"));
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await screen.findByText(pola)).toBeTruthy();
    expect(screen.getByRole("form", { name: "Ubah sub-peran Staf Sintetis" })).toBeTruthy();
  });

  test("batal menutup form tanpa memanggil API", async () => {
    const ubahSubPeran = vi.fn(() => ok({ granted: [], revoked: [] }));
    const f = await buka(klienUji({ ubahSubPeran }));
    fireEvent.click(within(f).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("form")).toBeNull();
    expect(ubahSubPeran).not.toHaveBeenCalled();
  });
});

describe("klien, model, dan menu", () => {
  test("klien: PUT ke /bff dengan CSRF dan badan sub_roles; NIK hanya bila diberikan", async () => {
    const dipanggil: { r: Request; badan: string }[] = [];
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ r, badan: await r.clone().text() });
      return new Response(JSON.stringify({ data: { account_id: ID_STAF, granted: [], revoked: [] } }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as unknown as typeof fetch;
    const klien = buatKlienAdmin("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    await klien.ubahSubPeran(ID_STAF, ["verifier"], NIK_SINTETIS);
    await klien.ubahSubPeran(ID_STAF, ["content"]);
    await klien.daftar();
    expect(dipanggil.map((d) => d.r.method)).toEqual(["PUT", "PUT", "GET"]);
    const [satu, dua, tiga] = dipanggil;
    if (satu === undefined || dua === undefined || tiga === undefined) throw new Error("permintaan tidak terkirim");
    expect(new URL(satu.r.url).pathname).toBe(`/bff/backoffice/v1/admin-accounts/${ID_STAF}/sub-roles`);
    expect(satu.r.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(JSON.parse(satu.badan)).toEqual({ sub_roles: ["verifier"], staff_nik: NIK_SINTETIS });
    expect(JSON.parse(dua.badan)).toEqual({ sub_roles: ["content"] });
    expect(new URL(tiga.r.url).pathname).toBe("/bff/backoffice/v1/admin-accounts");
  });

  test("galat klien: teks dari kode dan status, jaringan putus = 503, isi mentah tidak diteruskan", async () => {
    expect(galatAdmin(409, amplopGalat(RC.superAdminTerakhir)).pesan).toMatch(/Super Admin aktif terakhir/);
    expect(galatAdmin(403, amplopGalat(RC.csrfDitolak)).pesan).toMatch(/Muat ulang/);
    expect(galatAdmin(403, null).pesan).toMatch(/bukan Super Admin/);
    expect(galatAdmin(500, "x").pesan).toBe("Permintaan gagal. Coba lagi.");
    const putus = (() => Promise.reject(new Error("putus"))) as unknown as typeof fetch;
    const klien = buatKlienAdmin("csrf", { basis: "http://bff.test/bff", fetch: putus });
    const h = await klien.daftar();
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.status).toBe(503);
  });

  test("model: aturan pemeriksaan sisi klien", () => {
    expect(periksaPerubahan(["content"], [], "")).toEqual({ subPeran: "Pilih minimal satu sub-peran." });
    expect(periksaPerubahan(["content"], ["auditor", "finance"], "").subPeran).toMatch(/Pemisahan tugas/);
    expect(periksaPerubahan(["content"], ["content"], "").subPeran).toMatch(/sama/);
    expect(periksaPerubahan(["content"], ["finance"], "")).toEqual({});
    expect(periksaPerubahan(["content"], ["verifier"], "123").nik).toBeDefined();
    expect(periksaPerubahan(["verifier"], ["verifier", "content"], "")).toEqual({});
    expect(perluNik(["verifier"], ["verifier", "content"])).toBe(false);
    expect(perluNik(["content"], ["verifier"])).toBe(true);
  });

  test("halaman server tanpa sesi gagal tertutup (mengalihkan ke login)", async () => {
    await expect(halaman.default()).rejects.toBeDefined();
  });

  test("menu Kelola admin hanya untuk Super Admin", () => {
    const href = (s: string[]) => menuUntuk(s, ITEM_NAV).map((i) => i.href);
    expect(href(["Super Admin"])).toContain("/kelola-admin");
    for (const peran of ["Verifikator", "Layanan Pelanggan", "Keuangan", "Konten", "Auditor", "Petugas PDP"]) {
      expect(href([peran])).not.toContain("/kelola-admin");
    }
  });
});
