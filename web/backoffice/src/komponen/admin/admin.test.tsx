import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/kelola-admin/page.tsx";
import { buatKlienAdmin, galatAdmin, type KlienAdmin } from "../../lib/admin/klien.ts";
import { bisaBatalkanUndangan, catatanPemberitahuan, periksaAkunBaru, periksaAplikasi, periksaPerubahan, perluNik, type AkunAdmin } from "../../lib/admin/model.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { PanelKelolaAdmin } from "./PanelKelolaAdmin.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

const ID_SAYA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01";
const ID_STAF = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02";
const ID_NONAKTIF = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03";
const ID_DIPROSES = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a04";
const ID_MENUNGGU = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a05";
const ID_DIBATALKAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a06";
const NIK_SINTETIS = "9900000000000007";

const akun = (o: Partial<AkunAdmin> = {}): AkunAdmin => ({
  account_id: ID_STAF,
  email: "staf@ruangsehat.example",
  full_name: "Staf Sintetis",
  status: "active",
  sub_roles: ["content"],
  apps: ["public_site"],
  is_self: false,
  ...o,
});

const DAFTAR: readonly AkunAdmin[] = [
  akun({
    account_id: ID_SAYA,
    full_name: "Super Sintetis",
    sub_roles: ["super_admin"],
    apps: ["patient_app", "practitioner_app", "corporate_web", "partner_portal", "public_site", "general"],
    is_self: true,
  }),
  akun(),
  akun({ account_id: ID_NONAKTIF, full_name: "Lama Sintetis", status: "inactive", sub_roles: ["finance"] }),
  akun({ account_id: ID_DIPROSES, full_name: "Baru Sintetis", status: "pending_provisioning", sub_roles: ["content"] }),
  akun({ account_id: ID_MENUNGGU, full_name: "Tunggu Sintetis", email: "tunggu@ruangsehat.example", status: "pending_activation", sub_roles: ["finance"] }),
  akun({ account_id: ID_DIBATALKAN, full_name: "Batal Sintetis", status: "invitation_cancelled", sub_roles: [] }),
];

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatAdmin(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienAdmin> = {}): KlienAdmin {
  return {
    daftar: () => ok(DAFTAR),
    ubahSubPeran: () => ok({ granted: ["finance" as const], revoked: ["content" as const] }),
    buat: () => ok({ account_id: ID_DIPROSES, status: "pending_provisioning" }),
    nonaktifkan: (id) => ok({ account_id: id, status: "inactive" }),
    batalkanUndangan: (id) => ok({ account_id: id, status: "invitation_cancelled" }),
    ubahAplikasi: () => ok({ granted: ["general" as const], revoked: [] }),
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
    // Email, sub-peran, dan aplikasi tampil dua kali di DOM: kolomnya (desktop) dan ringkasan berlabel (ponsel, TD-1501).
    expect(within(staf).getAllByText("staf@ruangsehat.example")).toHaveLength(2);
    expect(within(staf).getByText(/Aktif/)).toBeTruthy();
    expect(within(staf).getAllByText("Konten")).toHaveLength(2);
    expect(within(staf).getByRole("button", { name: "Ubah sub-peran Staf Sintetis" })).toBeTruthy();
    const saya = baris("Super Sintetis");
    expect(within(saya).getAllByText("Super Admin")).toHaveLength(2);
    expect(within(saya).getByText("Akun Anda")).toBeTruthy();
    expect(within(saya).queryByRole("button")).toBeNull();
    expect(within(baris("Lama Sintetis")).queryByRole("button")).toBeNull();
    // Undangan yang masih diproses worker IdP: label sendiri, hanya dapat dibatalkan (TD-653; ubah/nonaktifkan 3005).
    const baru = baris("Baru Sintetis");
    expect(within(baru).getByText(/Undangan diproses/)).toBeTruthy();
    expect(within(baru).getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Batalkan undangan Baru Sintetis"]);
    expect(within(staf).getByRole("button", { name: "Nonaktifkan Staf Sintetis" })).toBeTruthy();
    expect(within(staf).queryByRole("button", { name: /Batalkan undangan/ })).toBeNull();
    // Undangan terkirim: ubah sub-peran atau batalkan undangan (bukan nonaktifkan).
    const tunggu = baris("Tunggu Sintetis");
    expect(within(tunggu).getByText(/Menunggu aktivasi/)).toBeTruthy();
    expect(within(tunggu).getByRole("button", { name: "Ubah sub-peran Tunggu Sintetis" })).toBeTruthy();
    expect(within(tunggu).getByRole("button", { name: "Batalkan undangan Tunggu Sintetis" })).toBeTruthy();
    expect(within(tunggu).queryByRole("button", { name: /Nonaktifkan/ })).toBeNull();
    // Undangan dibatalkan: status sendiri, tanpa aksi, tanpa sub-peran.
    const batal = baris("Batal Sintetis");
    expect(within(batal).getByText("Undangan dibatalkan")).toBeTruthy();
    expect(within(batal).getByText("Sedang dihapus")).toBeTruthy();
    expect(within(batal).queryByRole("button")).toBeNull();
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

  // trace: US-208 AC8 (pemberian sub-peran sensitif diberitahukan ke Super Admin dan Auditor; US-1003 bagian admin)
  test("sub-peran sensitif baru menampilkan catatan pemberitahuan email, yang tidak sensitif tidak", async () => {
    const f = await buka(klienUji({}));
    expect(within(f).queryByText(/diberitahukan lewat email/)).toBeNull();
    fireEvent.click(within(f).getByLabelText("Layanan Pelanggan"));
    expect(within(f).queryByText(/diberitahukan lewat email/)).toBeNull();
    fireEvent.click(within(f).getByLabelText("Keuangan"));
    expect(
      within(f).getByText("Pemberian sub-peran Keuangan diberitahukan lewat email ke semua Super Admin dan Auditor aktif."),
    ).toBeTruthy();
    fireEvent.click(within(f).getByLabelText("Keuangan"));
    expect(within(f).queryByText(/diberitahukan lewat email/)).toBeNull();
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

describe("tambah admin", () => {
  const buka = async (klien: KlienAdmin) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klien} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Tambah admin" }));
    return screen.getByRole("dialog", { name: "Tambah admin" });
  };

  // trace: US-208 AC1 (undangan diproses worker IdP, TD-102)
  test("mengirim email, nama, dan sub-peran; pesan undangan diproses lalu daftar dimuat ulang", async () => {
    const buat = vi.fn(() => ok({ account_id: ID_DIPROSES, status: "pending_provisioning" }));
    const daftar = vi.fn(() => ok(DAFTAR));
    const d = await buka(klienUji({ buat, daftar }));
    fireEvent.change(within(d).getByLabelText("Email kerja"), { target: { value: " Baru@RuangSehat.example " } });
    fireEvent.change(within(d).getByLabelText("Nama lengkap"), { target: { value: "Baru Sintetis" } });
    fireEvent.click(within(d).getByLabelText("Konten"));
    fireEvent.click(within(d).getByLabelText("Situs Ruang Sehat"));
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    expect(await screen.findByText(/Undangan untuk baru@ruangsehat.example sedang diproses/)).toBeTruthy();
    expect(buat).toHaveBeenCalledWith({ email: "Baru@RuangSehat.example", namaLengkap: "Baru Sintetis", subPeran: ["content"], aplikasi: ["public_site"] });
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  // trace: US-208 AC1, AC6, US-201 AC8 (negatif sisi klien: tanpa panggilan API)
  test("isian kosong, Auditor digabung, dan NIK Verifikator kurang ditolak di layar", async () => {
    const buat = vi.fn(() => ok({ account_id: ID_DIPROSES, status: "pending_provisioning" }));
    const d = await buka(klienUji({ buat }));
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    expect(await within(d).findByText("Masukkan alamat email kerja yang valid.")).toBeTruthy();
    expect(within(d).getByText("Nama lengkap wajib diisi.")).toBeTruthy();
    expect(within(d).getByText("Pilih minimal satu sub-peran.")).toBeTruthy();
    // CR-063: minimal satu aplikasi Back Office.
    expect(within(d).getByText("Pilih minimal satu aplikasi.")).toBeTruthy();
    fireEvent.click(within(d).getByLabelText("Auditor"));
    fireEvent.click(within(d).getByLabelText("Verifikator"));
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    expect(await within(d).findByText(/Pemisahan tugas/)).toBeTruthy();
    const nik = within(d).getByLabelText<HTMLInputElement>(/NIK staf/);
    expect(nik.type).toBe("password");
    expect(within(d).getByText("NIK staf harus 16 digit angka.")).toBeTruthy();
    expect(buat).not.toHaveBeenCalled();
  });

  // trace: TD-2898 (galat sisi klien memindahkan fokus ke isian bergalat pertama, urut layar)
  test("galat sisi klien: fokus ke isian bergalat pertama, termasuk kelompok kotak centang, tanpa panggilan API", async () => {
    const buat = vi.fn(() => ok({ account_id: ID_DIPROSES, status: "pending_provisioning" }));
    const d = await buka(klienUji({ buat }));
    const kirim = () => {
      fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    };
    const fokusDi = async (el: HTMLElement) => {
      await waitFor(() => {
        expect(document.activeElement).toBe(el);
      });
    };
    kirim();
    await fokusDi(within(d).getByLabelText("Email kerja"));
    fireEvent.change(within(d).getByLabelText("Email kerja"), { target: { value: "v@ruangsehat.example" } });
    kirim();
    await fokusDi(within(d).getByLabelText("Nama lengkap"));
    fireEvent.change(within(d).getByLabelText("Nama lengkap"), { target: { value: "Admin Sintetis" } });
    kirim();
    const subPeran = within(d).getByRole("group", { name: "Sub-peran" });
    await fokusDi(within(subPeran).getAllByRole("checkbox")[0] ?? subPeran);
    expect(document.getElementById(subPeran.getAttribute("aria-describedby") ?? "")?.textContent).toContain("Pilih minimal satu sub-peran.");
    fireEvent.click(within(d).getByLabelText("Konten"));
    kirim();
    const aplikasi = within(d).getByRole("group", { name: "Aplikasi Back Office" });
    await fokusDi(within(aplikasi).getAllByRole("checkbox")[0] ?? aplikasi);
    expect(subPeran.getAttribute("aria-describedby")).toBeNull();
    expect(buat).not.toHaveBeenCalled();
  });

  test("Verifikator dengan NIK: NIK dikirim sekali dan tidak pernah tampil atau tercatat", async () => {
    const buat = vi.fn(() => gagal(422));
    const d = await buka(klienUji({ buat }));
    fireEvent.change(within(d).getByLabelText("Email kerja"), { target: { value: "v@ruangsehat.example" } });
    fireEvent.change(within(d).getByLabelText("Nama lengkap"), { target: { value: "Verifikator Sintetis" } });
    fireEvent.click(within(d).getByLabelText("Verifikator"));
    fireEvent.click(within(d).getByLabelText("Aplikasi Pasien"));
    fireEvent.change(within(d).getByLabelText(/NIK staf/), { target: { value: NIK_SINTETIS } });
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    await waitFor(() => {
      expect(buat).toHaveBeenCalledWith({
        email: "v@ruangsehat.example",
        namaLengkap: "Verifikator Sintetis",
        subPeran: ["verifier"],
        aplikasi: ["patient_app"],
        nikStaf: NIK_SINTETIS,
      });
    });
    expect(await within(d).findByText("Admin belum ditambahkan")).toBeTruthy();
    expect(within(d).getByLabelText<HTMLInputElement>(/NIK staf/).value).toBe("");
    expect(document.body.textContent).not.toContain(NIK_SINTETIS);
    for (const s of Object.values(konsol)) expect(JSON.stringify(s.mock.calls)).not.toContain(NIK_SINTETIS);
  });

  test("email sudah dipakai: pesan khusus dan dialog tetap terbuka; Batal menutup tanpa API", async () => {
    const dipakai = {
      metadata: { rc: "1001", message: "Data tidak valid", errors: [{ field: "email", message: "Email sudah terdaftar", code: "already_registered" }] },
    };
    const buat = vi.fn(() => Promise.resolve(galatAdmin(422, dipakai)));
    const d = await buka(klienUji({ buat }));
    fireEvent.change(within(d).getByLabelText("Email kerja"), { target: { value: "staf@ruangsehat.example" } });
    fireEvent.change(within(d).getByLabelText("Nama lengkap"), { target: { value: "Kembar" } });
    fireEvent.click(within(d).getByLabelText("Konten"));
    fireEvent.click(within(d).getByLabelText("Umum"));
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    expect(await within(d).findByText("Email ini sudah dipakai akun admin lain.")).toBeTruthy();
    fireEvent.click(within(d).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(buat).toHaveBeenCalledTimes(1);
  });
});

describe("ubah aplikasi Back Office (CR-063)", () => {
  const buka = async (klien: KlienAdmin) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klien} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Ubah aplikasi Staf Sintetis" }));
    return screen.getByRole("dialog", { name: "Aplikasi Staf Sintetis" });
  };

  // trace: CR-063, KEPUTUSAN-1850 (kolom aplikasi di daftar; akun sendiri, nonaktif, dan dibatalkan tanpa tombol)
  test("daftar menampilkan aplikasi per admin; tombol hanya untuk akun lain yang belum nonaktif", async () => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji()} />);
    await screen.findByText("Staf Sintetis");
    expect(screen.getByRole("columnheader", { name: "Aplikasi" })).toBeTruthy();
    expect(within(baris("Staf Sintetis")).getByRole("list", { name: "Aplikasi Staf Sintetis" }).textContent).toBe("Situs Ruang Sehat");
    // Keenam aplikasi diringkas satu label.
    expect(within(baris("Super Sintetis")).getByRole("list", { name: "Aplikasi Super Sintetis" }).textContent).toBe("Semua aplikasi");
    expect(within(baris("Super Sintetis")).queryByRole("button", { name: /Ubah aplikasi/ })).toBeNull();
    expect(within(baris("Lama Sintetis")).queryByRole("button", { name: /Ubah aplikasi/ })).toBeNull();
    expect(within(baris("Batal Sintetis")).queryByRole("button", { name: /Ubah aplikasi/ })).toBeNull();
  });

  test("mengirim seluruh aplikasi yang dipilih; pesan sukses dan daftar dimuat ulang", async () => {
    const ubahAplikasi = vi.fn(() => ok({ granted: ["general" as const], revoked: [] }));
    const daftar = vi.fn(() => ok(DAFTAR));
    const d = await buka(klienUji({ ubahAplikasi, daftar }));
    expect(within(d).getByLabelText<HTMLInputElement>("Situs Ruang Sehat").checked).toBe(true);
    fireEvent.click(within(d).getByLabelText("Umum"));
    fireEvent.click(within(d).getByRole("button", { name: "Simpan aplikasi" }));
    expect(await screen.findByText(/Aplikasi Staf Sintetis diperbarui/)).toBeTruthy();
    expect(ubahAplikasi).toHaveBeenCalledWith(ID_STAF, ["public_site", "general"]);
    expect(daftar).toHaveBeenCalledTimes(2);
  });

  test("negatif sisi klien: kosong atau tidak berubah ditolak tanpa panggilan API", async () => {
    const ubahAplikasi = vi.fn(() => ok({ granted: [], revoked: [] }));
    const d = await buka(klienUji({ ubahAplikasi }));
    fireEvent.click(within(d).getByRole("button", { name: "Simpan aplikasi" }));
    expect(await within(d).findByText("Aplikasi sama dengan yang sudah dipegang.")).toBeTruthy();
    fireEvent.click(within(d).getByLabelText("Situs Ruang Sehat"));
    fireEvent.click(within(d).getByRole("button", { name: "Simpan aplikasi" }));
    expect(await within(d).findByText("Pilih minimal satu aplikasi.")).toBeTruthy();
    expect(ubahAplikasi).not.toHaveBeenCalled();
  });

  test("409 dari API: pesan khusus aplikasi (Super Admin/Auditor terakhir dengan Umum, akun sendiri)", async () => {
    const klien = buatKlienAdmin("csrf", {
      basis: "http://bff.test/bff",
      fetch: (() => Promise.resolve(new Response(JSON.stringify(amplopGalat(RC.superAdminTerakhir)), { status: 409, headers: { "content-type": "application/json" } }))) as unknown as typeof fetch,
    });
    const h = await klien.ubahAplikasi(ID_STAF, ["patient_app"]);
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.pesan).toMatch(/aplikasi Umum/);
    const d = await buka(klienUji({ ubahAplikasi: () => Promise.resolve(h) }));
    fireEvent.click(within(d).getByLabelText("Aplikasi Pasien"));
    fireEvent.click(within(d).getByRole("button", { name: "Simpan aplikasi" }));
    expect(await within(d).findByText(/aplikasi Umum/)).toBeTruthy();
  });

  test("klien: PUT ke /bff/.../apps dengan CSRF dan badan apps", async () => {
    const dipanggil: { r: Request; badan: string }[] = [];
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ r, badan: await r.clone().text() });
      return new Response(JSON.stringify({ data: { account_id: ID_STAF, granted: ["general"], revoked: [] } }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as unknown as typeof fetch;
    const klien = buatKlienAdmin("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    const h = await klien.ubahAplikasi(ID_STAF, ["general"]);
    expect(h.ok && h.data.granted).toEqual(["general"]);
    expect(dipanggil[0]?.r.method).toBe("PUT");
    expect(new URL(dipanggil[0]?.r.url ?? "").pathname).toBe(`/bff/backoffice/v1/admin-accounts/${ID_STAF}/apps`);
    expect(dipanggil[0]?.r.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(JSON.parse(dipanggil[0]?.badan ?? "")).toEqual({ apps: ["general"] });
  });
});

describe("nonaktifkan admin", () => {
  const buka = async (klien: KlienAdmin) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klien} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Nonaktifkan Staf Sintetis" }));
    return screen.getByRole("alertdialog", { name: "Nonaktifkan Staf Sintetis?" });
  };

  // trace: US-208 AC2, AC5 (alasan wajib; akses langsung tertutup)
  test("alasan wajib; sesudah dikirim pesan sukses dan daftar dimuat ulang", async () => {
    const nonaktifkan = vi.fn((id: string) => ok({ account_id: id, status: "inactive" }));
    const daftar = vi.fn(() => ok(DAFTAR));
    const d = await buka(klienUji({ nonaktifkan, daftar }));
    fireEvent.click(within(d).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(d).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(nonaktifkan).not.toHaveBeenCalled();
    fireEvent.change(within(d).getByLabelText("Alasan (wajib)"), { target: { value: "Kontrak berakhir" } });
    fireEvent.click(within(d).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await screen.findByText(/Akun Staf Sintetis dinonaktifkan/)).toBeTruthy();
    expect(nonaktifkan).toHaveBeenCalledWith(ID_STAF, "Kontrak berakhir");
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  // trace: US-208 AC2, AC7 (penolakan aturan tampil, dialog tetap terbuka)
  test.each([
    [RC.superAdminTerakhir, /Super Admin aktif terakhir/],
    [RC.auditorTerakhir, /Auditor aktif terakhir/],
    [RC.konflikStatus, /sudah nonaktif atau undangannya masih diproses/],
  ])("galat 409 %s tampil di dialog", async (kode, pola) => {
    const d = await buka(klienUji({ nonaktifkan: () => gagal(409, kode) }));
    fireEvent.change(within(d).getByLabelText("Alasan (wajib)"), { target: { value: "Uji" } });
    fireEvent.click(within(d).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(d).findByText(pola)).toBeTruthy();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });
});

describe("batalkan undangan", () => {
  const buka = async (klien: KlienAdmin, nama = "Tunggu Sintetis") => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klien} />);
    await screen.findByText(nama);
    fireEvent.click(screen.getByRole("button", { name: `Batalkan undangan ${nama}` }));
    return screen.getByRole("alertdialog", { name: `Batalkan undangan untuk ${nama}?` });
  };

  // trace: US-208 TD-653 (konfirmasi menjelaskan efek; tanpa alasan; sukses = pesan + daftar dimuat ulang)
  test("dialog menjelaskan efek, mengirim tanpa alasan, lalu pesan sukses dan daftar dimuat ulang", async () => {
    const batalkanUndangan = vi.fn((id: string) => ok({ account_id: id, status: "invitation_cancelled" }));
    const daftar = vi.fn(() => ok(DAFTAR));
    const d = await buka(klienUji({ batalkanUndangan, daftar }));
    expect(within(d).getByText(/tunggu@ruangsehat\.example langsung tidak berlaku/)).toBeTruthy();
    expect(within(d).getByText(/sub-peran yang diberikan bersama undangan dicabut/)).toBeTruthy();
    expect(within(d).queryByRole("textbox")).toBeNull();
    fireEvent.click(within(d).getByRole("button", { name: "Batalkan undangan" }));
    expect(await screen.findByText(/Undangan untuk Tunggu Sintetis dibatalkan/)).toBeTruthy();
    expect(batalkanUndangan).toHaveBeenCalledWith(ID_MENUNGGU);
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  // trace: US-208 TD-653 (undangan yang masih diproses juga dapat dibatalkan)
  test("undangan yang masih diproses dapat dibatalkan", async () => {
    const batalkanUndangan = vi.fn((id: string) => ok({ account_id: id, status: "invitation_cancelled" }));
    const d = await buka(klienUji({ batalkanUndangan }), "Baru Sintetis");
    fireEvent.click(within(d).getByRole("button", { name: "Batalkan undangan" }));
    expect(await screen.findByText(/Undangan untuk Baru Sintetis dibatalkan/)).toBeTruthy();
    expect(batalkanUndangan).toHaveBeenCalledWith(ID_DIPROSES);
  });

  // trace: US-208 TD-653 (Kembali menutup tanpa API)
  test("Kembali menutup dialog tanpa memanggil API", async () => {
    const batalkanUndangan = vi.fn();
    const d = await buka(klienUji({ batalkanUndangan }));
    fireEvent.click(within(d).getByRole("button", { name: "Kembali" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(batalkanUndangan).not.toHaveBeenCalled();
  });

  // trace: US-208 TD-653 (NEGATIF: undangan baru saja diterima/dibatalkan = 409 3005; pesan di dialog, daftar dimuat ulang)
  test("409 3005: pesan khusus di dialog dan daftar dimuat ulang; 403 dan 503 tampil tanpa menutup dialog", async () => {
    const daftar = vi.fn(() => ok(DAFTAR));
    const konflik = Promise.resolve({
      ok: false as const,
      status: 409,
      kode: RC.konflikStatus,
      pesan: "Undangan ini tidak dapat dibatalkan lagi: sudah diterima, sudah dibatalkan, atau akunnya sudah nonaktif.",
    });
    const d = await buka(klienUji({ batalkanUndangan: () => konflik, daftar }));
    fireEvent.click(within(d).getByRole("button", { name: "Batalkan undangan" }));
    expect(await within(d).findByText(/tidak dapat dibatalkan lagi/)).toBeTruthy();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
    await waitFor(() => {
      expect(daftar).toHaveBeenCalledTimes(2);
    });
    cleanup();
    for (const [status, pola] of [
      [403, /bukan Super Admin/],
      [503, /tidak tersedia/],
    ] as const) {
      const d2 = await buka(klienUji({ batalkanUndangan: () => gagal(status) }));
      fireEvent.click(within(d2).getByRole("button", { name: "Batalkan undangan" }));
      expect(await within(d2).findByText(pola)).toBeTruthy();
      cleanup();
    }
  });
});

describe("klien, model, dan menu", () => {
  test("klien: POST batal undangan tanpa badan dengan CSRF; 409 3005 memakai pesan batal undangan", async () => {
    const dipanggil: { r: Request; badan: string }[] = [];
    let jawab = 200;
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ r, badan: await r.clone().text() });
      const badan = jawab === 200 ? { data: { account_id: ID_MENUNGGU, status: "invitation_cancelled" } } : amplopGalat(RC.konflikStatus);
      return new Response(JSON.stringify(badan), { status: jawab, headers: { "content-type": "application/json" } });
    }) as unknown as typeof fetch;
    const klien = buatKlienAdmin("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    const h = await klien.batalkanUndangan(ID_MENUNGGU);
    expect(h.ok && h.data.status).toBe("invitation_cancelled");
    jawab = 409;
    const g = await klien.batalkanUndangan(ID_MENUNGGU);
    expect(g.ok).toBe(false);
    if (!g.ok) {
      expect(g.kode).toBe(RC.konflikStatus);
      expect(g.pesan).toMatch(/tidak dapat dibatalkan lagi/);
    }
    expect(dipanggil.map((d) => [d.r.method, new URL(d.r.url).pathname])).toEqual([
      ["POST", `/bff/backoffice/v1/admin-accounts/${ID_MENUNGGU}/cancel-invitation`],
      ["POST", `/bff/backoffice/v1/admin-accounts/${ID_MENUNGGU}/cancel-invitation`],
    ]);
    expect(dipanggil.every((d) => d.r.headers.get("x-csrf-token") === "csrf-uji" && d.badan === "")).toBe(true);
    expect(bisaBatalkanUndangan(akun({ status: "pending_activation" }))).toBe(true);
    expect(bisaBatalkanUndangan(akun({ status: "pending_provisioning" }))).toBe(true);
    expect(bisaBatalkanUndangan(akun({ status: "pending_activation", is_self: true }))).toBe(false);
    for (const status of ["active", "inactive", "invitation_cancelled"] as const) {
      expect(bisaBatalkanUndangan(akun({ status }))).toBe(false);
    }
  });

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

  test("klien: POST buat (email/nama dirapikan, NIK hanya bila ada) dan POST nonaktifkan dengan alasan", async () => {
    const dipanggil: { r: Request; badan: string }[] = [];
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ r, badan: await r.clone().text() });
      return new Response(JSON.stringify({ data: { account_id: ID_STAF, status: "inactive" } }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as unknown as typeof fetch;
    const klien = buatKlienAdmin("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    await klien.buat({ email: " a@b.example ", namaLengkap: " Nama ", subPeran: ["content"], aplikasi: ["public_site"] });
    await klien.buat({ email: "v@b.example", namaLengkap: "V", subPeran: ["verifier"], aplikasi: ["patient_app", "corporate_web"], nikStaf: NIK_SINTETIS });
    const h = await klien.nonaktifkan(ID_STAF, " Kontrak berakhir ");
    expect(h.ok && h.data.status).toBe("inactive");
    expect(dipanggil.map((d) => [d.r.method, new URL(d.r.url).pathname])).toEqual([
      ["POST", "/bff/backoffice/v1/admin-accounts"],
      ["POST", "/bff/backoffice/v1/admin-accounts"],
      ["POST", `/bff/backoffice/v1/admin-accounts/${ID_STAF}/deactivate`],
    ]);
    expect(dipanggil.every((d) => d.r.headers.get("x-csrf-token") === "csrf-uji")).toBe(true);
    expect(JSON.parse(dipanggil[0]?.badan ?? "")).toEqual({ email: "a@b.example", full_name: "Nama", sub_roles: ["content"], apps: ["public_site"] });
    expect(JSON.parse(dipanggil[1]?.badan ?? "")).toEqual({
      email: "v@b.example",
      full_name: "V",
      sub_roles: ["verifier"],
      apps: ["patient_app", "corporate_web"],
      staff_nik: NIK_SINTETIS,
    });
    expect(JSON.parse(dipanggil[2]?.badan ?? "")).toEqual({ reason: "Kontrak berakhir" });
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
    expect(catatanPemberitahuan(["content"], ["content", "customer_service"])).toBeUndefined();
    expect(catatanPemberitahuan(["finance"], ["finance", "content"])).toBeUndefined();
    expect(catatanPemberitahuan(["verifier", "finance"], ["content"])).toBeUndefined();
    expect(catatanPemberitahuan([], ["privacy_officer", "super_admin", "content"])).toBe(
      "Pemberian sub-peran Super Admin, Petugas PDP diberitahukan lewat email ke semua Super Admin dan Auditor aktif.",
    );
    expect(catatanPemberitahuan(["content"], ["auditor"])).toMatch(/^Pemberian sub-peran Auditor /);
    expect(catatanPemberitahuan([], ["verifier"])).toMatch(/^Pemberian sub-peran Verifikator /);
    expect(periksaAkunBaru("a@b.example", "A", ["content"], "", ["general"])).toEqual({});
    expect(periksaAkunBaru("bukan", " ", [], "", [])).toEqual({
      email: "Masukkan alamat email kerja yang valid.",
      nama: "Nama lengkap wajib diisi.",
      subPeran: "Pilih minimal satu sub-peran.",
      aplikasi: "Pilih minimal satu aplikasi.",
    });
    expect(periksaAkunBaru("a@b.example", "A", ["verifier"], "12", ["patient_app"]).nik).toBeDefined();
    expect(periksaAkunBaru("a@b.example", "A", ["verifier"], NIK_SINTETIS, ["patient_app"])).toEqual({});
    expect(periksaAplikasi(["general"], [])).toBe("Pilih minimal satu aplikasi.");
    expect(periksaAplikasi(["general", "patient_app"], ["patient_app", "general"])).toMatch(/sama/);
    expect(periksaAplikasi(["general"], ["general", "public_site"])).toBeUndefined();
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

// trace: TD-1501 (tabel kelola admin di ponsel 390 px, varian aksi-bawah: tombol aksi satu baris di bawah baris)
describe("tabel kelola admin di ponsel", () => {
  test("Nama, Status, dan Aksi tetap; email, sub-peran, dan aplikasi berlabel di bawah nama; aksi satu baris penuh", async () => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji()} />);
    await screen.findByText("Staf Sintetis");
    const tabel = screen.getByRole("table", { name: "Akun admin Ruang Sehat" });
    periksaTabelRingkas(tabel, {
      tetap: ["Nama", "Status", "Aksi"],
      sembunyi: ["Email", "Sub-peran", "Aplikasi"],
      label: ["Email", "Sub-peran", "Aplikasi"],
      aksiBawah: true,
    });
    // Tombol aksi hanya ada sekali (tidak digandakan di ringkasan), di sel aksi baris penuh.
    const staf = baris("Staf Sintetis");
    expect(within(staf).getAllByRole("button", { name: "Ubah sub-peran Staf Sintetis" })).toHaveLength(1);
    expect(within(staf).getByRole("button", { name: "Ubah sub-peran Staf Sintetis" }).closest("td")?.classList.contains("rs-sel-aksi")).toBe(true);
  });
});

// trace: bo35 (galat server dialog akun admin lewat PesanGalat; 401 = "Masuk lagi"; 422 isian di bawah isiannya)
describe("dialog akun admin: galat server lewat PesanGalat (bo35)", () => {
  const KASUS = [
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, undefined, false],
    [503, undefined, false],
  ] as const;
  const g422 = (errors: readonly unknown[]) => Promise.resolve(galatAdmin(422, amplopGalat(RC.dataTidakValid, errors)));
  const periksaTautan = async (wadah: HTMLElement, judul: string, ada: boolean) => {
    const alert = (await within(wadah).findByText(judul)).closest<HTMLElement>("[role='alert']") ?? wadah;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    if (ada) {
      expect(within(alert).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toContain("/auth/login?return_to=");
      expect(alert.textContent).toContain("Sesi Anda berakhir");
    }
  };

  async function nonaktifkanDengan(nonaktifkan: KlienAdmin["nonaktifkan"]) {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ nonaktifkan })} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Nonaktifkan Staf Sintetis" }));
    const d = screen.getByRole("alertdialog", { name: "Nonaktifkan Staf Sintetis?" });
    fireEvent.change(within(d).getByLabelText("Alasan (wajib)"), { target: { value: "Kontrak berakhir" } });
    fireEvent.click(within(d).getByRole("button", { name: "Nonaktifkan akun" }));
    return d;
  }

  async function tambahDengan(buat: KlienAdmin["buat"], verifikator = false) {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ buat })} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Tambah admin" }));
    const d = screen.getByRole("dialog", { name: "Tambah admin" });
    fireEvent.change(within(d).getByLabelText("Email kerja"), { target: { value: "baru@ruangsehat.example" } });
    fireEvent.change(within(d).getByLabelText("Nama lengkap"), { target: { value: "Baru Sintetis" } });
    fireEvent.click(within(d).getByLabelText(verifikator ? "Verifikator" : "Konten"));
    fireEvent.click(within(d).getByLabelText("Umum"));
    if (verifikator) fireEvent.change(within(d).getByLabelText(/NIK staf/), { target: { value: NIK_SINTETIS } });
    fireEvent.click(within(d).getByRole("button", { name: "Kirim undangan" }));
    return d;
  }

  test.each(KASUS)("nonaktifkan admin gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const d = await nonaktifkanDengan(() => gagal(status, kode));
    await periksaTautan(d, "Akun belum dinonaktifkan", ada);
  });

  test.each(KASUS)("tambah admin gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const d = await tambahDengan(() => gagal(status, kode));
    await periksaTautan(d, "Admin belum ditambahkan", ada);
  });

  test.each(KASUS)("ubah aplikasi gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ ubahAplikasi: () => gagal(status, kode) })} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Ubah aplikasi Staf Sintetis" }));
    const d = screen.getByRole("dialog", { name: "Aplikasi Staf Sintetis" });
    fireEvent.click(within(d).getByLabelText("Umum"));
    fireEvent.click(within(d).getByRole("button", { name: "Simpan aplikasi" }));
    await periksaTautan(d, "Aplikasi tidak diubah", ada);
  });

  test.each(KASUS)("batalkan undangan gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ batalkanUndangan: () => gagal(status, kode) })} />);
    await screen.findByText("Tunggu Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Batalkan undangan Tunggu Sintetis" }));
    const d = screen.getByRole("alertdialog");
    fireEvent.click(within(d).getByRole("button", { name: "Batalkan undangan" }));
    await periksaTautan(d, "Undangan belum dibatalkan", ada);
  });

  test("nonaktifkan 422 reason: pesan server di bawah isian alasan, tanpa Alert; 422 tanpa isian = galat server", async () => {
    const nonaktifkan = vi
      .fn<KlienAdmin["nonaktifkan"]>()
      .mockImplementationOnce(() => g422([{ field: "reason", code: "invalid", message: "Alasan wajib diisi, maksimal 500 karakter" }]))
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid));
    const d = await nonaktifkanDengan(nonaktifkan);
    expect(await within(d).findByText("Alasan wajib diisi, maksimal 500 karakter")).toBeTruthy();
    expect(within(d).getByLabelText("Alasan (wajib)").getAttribute("aria-invalid")).toBe("true");
    expect(within(d).queryByText("Akun belum dinonaktifkan")).toBeNull();
    fireEvent.click(within(d).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(d).findByText("Akun belum dinonaktifkan")).toBeTruthy();
    expect(within(d).queryByText("Alasan wajib diisi, maksimal 500 karakter")).toBeNull();
  });

  test("tambah admin 422: email terdaftar dan NIK tampil di bawah isiannya, tanpa Alert galat server", async () => {
    const d = await tambahDengan(
      () =>
        g422([
          { field: "email", code: "already_registered", message: "Email sudah terdaftar" },
          { field: "staff_nik", code: "invalid_format", message: "NIK harus 16 digit angka" },
        ]),
      true,
    );
    const email = within(d).getByLabelText("Email kerja");
    expect(await within(d).findByText("Email ini sudah dipakai akun admin lain.")).toBeTruthy();
    expect(email.getAttribute("aria-invalid")).toBe("true");
    // Dialog panjang: isian bergalat pertama menerima fokus, sehingga tergulir ke layar.
    await waitFor(() => { expect(document.activeElement).toBe(email); });
    expect(within(d).getByText("NIK harus 16 digit angka")).toBeTruthy();
    expect(within(d).queryByText("Admin belum ditambahkan")).toBeNull();
  });

  test("ubah sub-peran 422 staff_nik di bawah isian NIK; 401 lewat PesanGalat dengan tautan", async () => {
    const ubahSubPeran = vi
      .fn<KlienAdmin["ubahSubPeran"]>()
      .mockImplementationOnce(() => g422([{ field: "staff_nik", code: "invalid_format", message: "NIK harus 16 digit angka" }]))
      .mockImplementationOnce(() => gagal(401, RC.belumLogin));
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ ubahSubPeran })} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Ubah sub-peran Staf Sintetis" }));
    const f = screen.getByRole("form", { name: "Ubah sub-peran Staf Sintetis" });
    fireEvent.click(within(f).getByLabelText("Verifikator"));
    fireEvent.change(within(f).getByLabelText(/NIK staf/), { target: { value: NIK_SINTETIS } });
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await within(f).findByText("NIK harus 16 digit angka")).toBeTruthy();
    expect(within(f).queryByRole("link", { name: "Masuk lagi" })).toBeNull();
    fireEvent.change(within(f).getByLabelText(/NIK staf/), { target: { value: NIK_SINTETIS } });
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    expect(await within(f).findByRole("link", { name: "Masuk lagi" })).toBeTruthy();
  });

  test("ubah sub-peran 422 staff_nik saat isian NIK tidak tampil (data layar basi) tetap menampilkan galat server", async () => {
    const ubahSubPeran = vi
      .fn<KlienAdmin["ubahSubPeran"]>()
      .mockImplementationOnce(() => g422([{ field: "staff_nik", code: "required", message: "NIK wajib" }]));
    render(<PanelKelolaAdmin csrfToken="csrf" klien={klienUji({ ubahSubPeran })} />);
    await screen.findByText("Staf Sintetis");
    fireEvent.click(screen.getByRole("button", { name: "Ubah sub-peran Staf Sintetis" }));
    const f = screen.getByRole("form", { name: "Ubah sub-peran Staf Sintetis" });
    fireEvent.click(within(f).getByLabelText("Keuangan"));
    expect(within(f).queryByLabelText(/NIK staf/)).toBeNull();
    fireEvent.click(within(f).getByRole("button", { name: "Simpan" }));
    await waitFor(() => { expect(ubahSubPeran).toHaveBeenCalledTimes(1); });
    expect((await within(f).findAllByRole("alert")).length).toBeGreaterThan(0);
  });

  test("klien: isian hanya untuk 422; email terdaftar memakai teks layar", () => {
    const g = galatAdmin(422, amplopGalat(RC.dataTidakValid, [{ field: "email", code: "already_registered", message: "Email sudah terdaftar" }]));
    expect(g.isian).toEqual({ email: "Email ini sudah dipakai akun admin lain." });
    expect(galatAdmin(401, amplopGalat(RC.belumLogin, [{ field: "reason", code: "x", message: "y" }])).isian).toBeUndefined();
  });
});
