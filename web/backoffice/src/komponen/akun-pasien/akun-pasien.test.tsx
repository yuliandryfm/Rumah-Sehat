import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/akun-pasien/page.tsx";
import { buatKlienAkunPasien, galatAkunPasien, type KlienAkunPasien } from "../../lib/akun-pasien/klien.ts";
import { aksiAkun, periksaEmail, waktuWib, type AkunPasien } from "../../lib/akun-pasien/model.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { PanelAkunPasien } from "./PanelAkunPasien.tsx";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2071";
const EMAIL = "pasien.sintetis@contoh.invalid";

const akun = (o: Partial<AkunPasien> = {}): AkunPasien => ({
  account_id: ID,
  email: EMAIL,
  full_name: "Pasien Sintetis",
  status: "active",
  status_reason: null,
  status_changed_at: "2026-12-14T03:00:00Z",
  registered_at: "2026-11-20T08:15:00Z",
  anonymized: false,
  deactivation_state: null,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string, aksi?: "nonaktifkan" | "aktifkan") =>
  Promise.resolve(galatAkunPasien(status, kode === undefined ? {} : amplopGalat(kode), aksi));

function klienUji(o: Partial<KlienAkunPasien> = {}): KlienAkunPasien {
  return {
    cari: () => ok([akun()]),
    nonaktifkan: (id) => ok({ account_id: id, status: "inactive" }),
    aktifkan: (id) => ok({ account_id: id, status: "active" }),
    ...o,
  };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

function cariEmail(email = EMAIL): void {
  fireEvent.change(screen.getByLabelText(/Email akun pasien/), { target: { value: email } });
  fireEvent.click(screen.getByRole("button", { name: "Cari" }));
}

describe("cari akun pasien", () => {
  // trace: US-207 (cari dengan email lengkap; tanpa pencarian sebagian)
  test("email tidak lengkap ditolak di klien tanpa memanggil API", async () => {
    const cari = vi.fn(() => ok([akun()]));
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari })} />);
    cariEmail("pasien.sintetis");
    expect(await screen.findByText(/email akun pasien secara lengkap/)).toBeTruthy();
    expect(cari).not.toHaveBeenCalled();
  });

  test("hasil menampilkan nama, email, status, waktu, dan alasan terakhir", async () => {
    render(
      <PanelAkunPasien
        csrfToken="csrf"
        klien={klienUji({
          cari: () =>
            ok([akun({ status: "inactive", status_reason: "Laporan penyalahgunaan", deactivation_state: "completed" })]),
        })}
      />,
    );
    cariEmail();
    const kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText(EMAIL)).toBeTruthy();
    expect(within(kartu).getByText("Nonaktif")).toBeTruthy();
    expect(within(kartu).getByText("Laporan penyalahgunaan")).toBeTruthy();
    expect(within(kartu).getByRole("button", { name: "Aktifkan kembali" })).toBeTruthy();
    expect(within(kartu).queryByRole("button", { name: "Nonaktifkan akun" })).toBeNull();
  });

  test("tanpa hasil menampilkan petunjuk; 403 menampilkan layar tanpa akses", async () => {
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari: () => ok([]) })} />);
    cariEmail();
    expect(await screen.findByText(/Tidak ada akun pasien dengan email/)).toBeTruthy();
    cleanup();
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari: () => gagal(403, RC.tidakDiizinkan) })} />);
    cariEmail();
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
  });
});

describe("nonaktifkan dan aktifkan kembali", () => {
  // trace: US-207 AC1 (alasan wajib; dampak KU-10 disebut di dialog)
  test("nonaktifkan mewajibkan alasan, mengirimnya, lalu memuat ulang hasil", async () => {
    const nonaktifkan = vi.fn((id: string) => ok({ account_id: id, status: "inactive" }));
    const cari = vi.fn(() => ok([akun()]));
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ nonaktifkan, cari })} />);
    cariEmail();
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan akun" }));
    const dialog = screen.getByRole("alertdialog", { name: "Nonaktifkan akun Pasien Sintetis?" });
    expect(within(dialog).getByText(/langsung keluar dari aplikasi/)).toBeTruthy();
    expect(within(dialog).getByText(/Tulis tanpa data pribadi/)).toBeTruthy();
    expect(within(dialog).queryByText(/Verifikasi identitas/)).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(dialog).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(nonaktifkan).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "  Laporan penyalahgunaan  " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan akun" }));
    await waitFor(() => {
      expect(nonaktifkan).toHaveBeenCalledWith(ID, "  Laporan penyalahgunaan  ");
    });
    expect(await screen.findByText(/dinonaktifkan. Pasien langsung keluar/)).toBeTruthy();
    expect(cari).toHaveBeenCalledTimes(2);
  });

  // trace: US-207 AC4 (aktifkan kembali; 409 3005 penonaktifan masih diproses)
  test("aktifkan kembali yang ditolak 3005 menampilkan pesan konflik dan memuat ulang", async () => {
    const cari = vi.fn(() => ok([akun({ status: "inactive", deactivation_state: "completed" })]));
    const aktifkan = vi.fn(() => gagal(409, RC.konflikStatus, "aktifkan"));
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari, aktifkan })} />);
    cariEmail();
    fireEvent.click(await screen.findByRole("button", { name: "Aktifkan kembali" }));
    const dialog = screen.getByRole("alertdialog", { name: "Aktifkan kembali akun Pasien Sintetis?" });
    // Catatan review keamanan 4: enabled=true membuka kunci brute force, jadi identitas diverifikasi lebih dulu.
    expect(within(dialog).getByText("Verifikasi identitas pemilik akun lebih dulu")).toBeTruthy();
    expect(within(dialog).getByText(/membuka kunci login akibat salah password berulang/)).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Identitas dikonfirmasi" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Aktifkan kembali" }));
    expect(await within(dialog).findByText(/penonaktifan sebelumnya masih diproses/)).toBeTruthy();
    await waitFor(() => {
      expect(cari).toHaveBeenCalledTimes(2);
    });
  });
});

describe("penonaktifan belum tuntas atau masih diproses", () => {
  // trace: US-207 AC4, review keamanan US-207 BLOKIR-2 (penonaktifan gagal: aktifkan kembali tidak ditawarkan; jalan
  // keluarnya nonaktifkan lagi)
  test("penonaktifan belum tuntas menampilkan peringatan dan nonaktifkan lagi, tanpa aktifkan kembali", async () => {
    const nonaktifkan = vi.fn((id: string) => ok({ account_id: id, status: "inactive" }));
    const aktifkan = vi.fn((id: string) => ok({ account_id: id, status: "active" }));
    const cari = vi.fn(() => ok([akun({ status: "inactive", deactivation_state: "incomplete" })]));
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari, nonaktifkan, aktifkan })} />);
    cariEmail();
    const kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText("Penonaktifan belum tuntas")).toBeTruthy();
    expect(within(kartu).queryByRole("button", { name: "Aktifkan kembali" })).toBeNull();
    fireEvent.click(within(kartu).getByRole("button", { name: "Nonaktifkan lagi" }));
    const dialog = screen.getByRole("alertdialog", { name: "Nonaktifkan lagi akun Pasien Sintetis?" });
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Penonaktifan belum tuntas" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan lagi" }));
    await waitFor(() => {
      expect(nonaktifkan).toHaveBeenCalledWith(ID, "Penonaktifan belum tuntas");
    });
    expect(aktifkan).not.toHaveBeenCalled();
    expect(await screen.findByText(/diproses ulang/)).toBeTruthy();
  });

  test("penonaktifan masih diproses tidak menawarkan aksi", async () => {
    render(
      <PanelAkunPasien
        csrfToken="csrf"
        klien={klienUji({ cari: () => ok([akun({ status: "inactive", deactivation_state: "processing" })]) })}
      />,
    );
    cariEmail();
    const kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText(/Penonaktifan masih diproses/)).toBeTruthy();
    expect(within(kartu).queryByRole("button")).toBeNull();
  });
});

describe("model dan klien", () => {
  test("aksi per status: aktif = nonaktifkan, nonaktif = aktifkan, lainnya tanpa aksi", () => {
    expect(aksiAkun(akun()).jenis).toBe("nonaktifkan");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "completed" })).jenis).toBe("aktifkan");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "processing" })).jenis).toBe("tidak-ada");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "incomplete" })).jenis).toBe("nonaktifkan-lagi");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "incomplete", anonymized: true })).jenis).toBe(
      "nonaktifkan-lagi",
    );
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "completed", anonymized: true })).jenis).toBe(
      "tidak-ada",
    );
    expect(aksiAkun(akun({ status: "pending_activation" })).jenis).toBe("tidak-ada");
  });

  test("periksa email dan format waktu WIB", () => {
    expect(periksaEmail(EMAIL)).toBeNull();
    expect(periksaEmail("pasien")).not.toBeNull();
    expect(waktuWib("2026-12-14T03:00:00Z")).toContain("WIB");
    expect(waktuWib("bukan-waktu")).toBe("bukan-waktu");
  });

  test("klien mengirim email dan alasan terpangkas ke endpoint yang benar lewat BFF", async () => {
    const terkirim: { url: string; body: unknown }[] = [];
    const fetchUji = (async (r: Request) => {
      terkirim.push({ url: r.url, body: await r.json() });
      const badan = r.url.endsWith("/patient-account-searches")
        ? { data: { items: [akun()] }, metadata: { rc: "0000", message: "Berhasil" } }
        : { data: { account_id: ID, status: "inactive" }, metadata: { rc: "0000", message: "Berhasil" } };
      return new Response(JSON.stringify(badan), { status: 200, headers: { "content-type": "application/json" } });
    }) as unknown as typeof fetch;
    const k = buatKlienAkunPasien("csrf", { basis: "http://bff.uji", fetch: fetchUji });
    const c = await k.cari(` ${EMAIL} `);
    expect(c.ok && c.data.length).toBe(1);
    await k.nonaktifkan(ID, " Alasan ");
    await k.aktifkan(ID, " Alasan ");
    expect(terkirim.map((t) => t.url)).toEqual([
      "http://bff.uji/backoffice/v1/patient-account-searches",
      `http://bff.uji/backoffice/v1/patient-accounts/${ID}/deactivate`,
      `http://bff.uji/backoffice/v1/patient-accounts/${ID}/reactivate`,
    ]);
    expect(terkirim.map((t) => t.body)).toEqual([{ email: EMAIL }, { reason: "Alasan" }, { reason: "Alasan" }]);
  });

  test("halaman server tanpa sesi gagal tertutup (mengalihkan ke login)", async () => {
    await expect(halaman.default()).rejects.toBeDefined();
  });

  test("menu Akun pasien hanya untuk Super Admin dan Layanan Pelanggan", () => {
    const href = (s: string[]) => menuUntuk(s, ITEM_NAV).map((i) => i.href);
    expect(href(["Super Admin"])).toContain("/akun-pasien");
    expect(href(["Layanan Pelanggan"])).toContain("/akun-pasien");
    for (const peran of ["Verifikator", "Keuangan", "Konten", "Auditor", "Petugas PDP"]) {
      expect(href([peran])).not.toContain("/akun-pasien");
    }
  });
});
