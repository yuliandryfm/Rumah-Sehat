import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/akun-pasien/page.tsx";
import { buatKlienAkunPasien, galatAkunPasien, galatAturUlang, type KlienAkunPasien } from "../../lib/akun-pasien/klien.ts";
import { aksiAkun, aksiAturUlang, periksaEmail, waktuWib, type AkunPasien } from "../../lib/akun-pasien/model.ts";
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
  factor_reset: { state: "none", requested_at: null, expires_at: null },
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
    aturUlangVerifikasi: (id) => ok({ account_id: id, request_id: ID, expires_at: "2026-12-14T04:00:00Z" }),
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
          cari: () => ok([akun({ status: "inactive", status_reason: "Laporan penyalahgunaan", deactivation_state: "completed" })]),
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
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji({ cari: () => ok([akun({ status: "inactive", deactivation_state: "processing" })]) })} />);
    cariEmail();
    const kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText(/Penonaktifan masih diproses/)).toBeTruthy();
    expect(within(kartu).queryByRole("button")).toBeNull();
  });
});

describe("atur ulang verifikasi WhatsApp (US-207 AC5)", () => {
  const menunggu = { state: "awaiting_confirmation", requested_at: "2026-12-14T03:00:00Z", expires_at: "2026-12-14T04:00:00Z" } as const;

  // trace: US-207 AC5, KU-03 (hanya Layanan Pelanggan ditawari; Super Admin tidak)
  test("tombol hanya untuk Layanan Pelanggan pada akun aktif", async () => {
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji()} />);
    cariEmail();
    let kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText("Verifikasi WhatsApp")).toBeTruthy();
    expect(within(kartu).queryByRole("button", { name: "Atur ulang verifikasi WhatsApp" })).toBeNull();
    cleanup();
    render(<PanelAkunPasien csrfToken="csrf" layananPelanggan klien={klienUji()} />);
    cariEmail();
    kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByRole("button", { name: "Atur ulang verifikasi WhatsApp" })).toBeTruthy();
  });

  // trace: US-207 AC5 (tautan ke email akun 60 menit; petugas tidak melihat atau mengatur kredensial; alasan wajib)
  test("dialog menjelaskan tautan ke email akun, tanpa isian kredensial, dan mewajibkan alasan", async () => {
    const aturUlangVerifikasi = vi.fn((id: string) => ok({ account_id: id, request_id: ID, expires_at: "2026-12-14T04:00:00Z" }));
    const cari = vi.fn(() => ok([akun()]));
    render(<PanelAkunPasien csrfToken="csrf" layananPelanggan klien={klienUji({ cari, aturUlangVerifikasi })} />);
    cariEmail();
    fireEvent.click(await screen.findByRole("button", { name: "Atur ulang verifikasi WhatsApp" }));
    const dialog = screen.getByRole("alertdialog", { name: "Atur ulang verifikasi WhatsApp Pasien Sintetis?" });
    expect(within(dialog).getByText(EMAIL)).toBeTruthy();
    expect(within(dialog).getByText(/berlaku 60 menit/)).toBeTruthy();
    expect(within(dialog).getByText(/nomor lama tetap berlaku/)).toBeTruthy();
    expect(within(dialog).getByText("Jangan minta kode atau password")).toBeTruthy();
    // Satu-satunya isian adalah alasan: tidak ada kolom nomor, kode, atau password.
    expect(within(dialog).getAllByRole("textbox")).toHaveLength(1);
    fireEvent.click(within(dialog).getByRole("button", { name: "Kirim tautan konfirmasi" }));
    expect(await within(dialog).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(aturUlangVerifikasi).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Ponsel hilang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Kirim tautan konfirmasi" }));
    await waitFor(() => {
      expect(aturUlangVerifikasi).toHaveBeenCalledWith(ID, "Ponsel hilang");
    });
    expect(await screen.findByText(new RegExp(`Tautan konfirmasi dikirim ke ${EMAIL}`))).toBeTruthy();
    expect(cari).toHaveBeenCalledTimes(2);
  });

  test("menunggu konfirmasi menampilkan batas waktu dan kirim tautan baru; diproses tanpa tombol", async () => {
    render(<PanelAkunPasien csrfToken="csrf" layananPelanggan klien={klienUji({ cari: () => ok([akun({ factor_reset: menunggu })]) })} />);
    cariEmail();
    const kartu = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(kartu).getByText("Menunggu konfirmasi pasien")).toBeTruthy();
    expect(within(kartu).getByText(new RegExp(waktuWib(menunggu.expires_at)))).toBeTruthy();
    fireEvent.click(within(kartu).getByRole("button", { name: "Kirim tautan baru" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText(/Tautan sebelumnya tidak berlaku lagi/)).toBeTruthy();
    cleanup();
    render(
      <PanelAkunPasien
        csrfToken="csrf"
        layananPelanggan
        klien={klienUji({ cari: () => ok([akun({ factor_reset: { ...menunggu, state: "processing" } })]) })}
      />,
    );
    cariEmail();
    const k2 = await screen.findByRole("article", { name: "Akun Pasien Sintetis" });
    expect(within(k2).getByText("Sedang diproses")).toBeTruthy();
    expect(within(k2).queryByRole("button", { name: /tautan|Atur ulang/ })).toBeNull();
  });

  test("penolakan API ditampilkan per kode: 403, 3149, 3005, 429", () => {
    expect(galatAturUlang(403, amplopGalat(RC.tidakDiizinkan)).pesan).toMatch(/Hanya Layanan Pelanggan/);
    expect(galatAturUlang(409, amplopGalat(RC.emailAkunBaruBerganti)).pesan).toMatch(/72 jam/);
    expect(galatAturUlang(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/akun tidak aktif/);
    expect(galatAturUlang(429, amplopGalat(RC.terlaluBanyakPermintaan)).pesan).toMatch(/3 kali/);
    expect(galatAturUlang(503, null).pesan).toMatch(/tidak tersedia/);
  });

  test("aksi atur ulang: bukan Layanan Pelanggan, akun tidak aktif, atau sedang diproses = tanpa aksi", () => {
    expect(aksiAturUlang(akun(), false)).toBeNull();
    expect(aksiAturUlang(akun(), true)).toBe("mulai");
    expect(aksiAturUlang(akun({ status: "inactive" }), true)).toBeNull();
    expect(aksiAturUlang(akun({ factor_reset: menunggu }), true)).toBe("kirim-ulang");
    expect(aksiAturUlang(akun({ factor_reset: { ...menunggu, state: "processing" } }), true)).toBeNull();
    expect(aksiAturUlang(akun({ factor_reset: { ...menunggu, state: "expired" } }), true)).toBe("mulai");
  });
});

describe("model dan klien", () => {
  test("aksi per status: aktif = nonaktifkan, nonaktif = aktifkan, lainnya tanpa aksi", () => {
    expect(aksiAkun(akun()).jenis).toBe("nonaktifkan");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "completed" })).jenis).toBe("aktifkan");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "processing" })).jenis).toBe("tidak-ada");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "incomplete" })).jenis).toBe("nonaktifkan-lagi");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "incomplete", anonymized: true })).jenis).toBe("nonaktifkan-lagi");
    expect(aksiAkun(akun({ status: "inactive", deactivation_state: "completed", anonymized: true })).jenis).toBe("tidak-ada");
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
    await k.aturUlangVerifikasi(ID, " Ponsel hilang ");
    expect(terkirim.map((t) => t.url)).toEqual([
      "http://bff.uji/backoffice/v1/patient-account-searches",
      `http://bff.uji/backoffice/v1/patient-accounts/${ID}/deactivate`,
      `http://bff.uji/backoffice/v1/patient-accounts/${ID}/reactivate`,
      `http://bff.uji/backoffice/v1/patient-accounts/${ID}/factor-resets`,
    ]);
    expect(terkirim.map((t) => t.body)).toEqual([{ email: EMAIL }, { reason: "Alasan" }, { reason: "Alasan" }, { reason: "Ponsel hilang" }]);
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

// trace: bo35 (galat server kedua dialog akun pasien lewat PesanGalat; 401 = "Masuk lagi"; 422 `reason` di bawah isian alasan)
describe("dialog akun pasien: galat server lewat PesanGalat (bo35)", () => {
  const KASUS = [
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
  ] as const;
  const badan = (kode: string | null, errors?: readonly unknown[]) => (kode === null ? {} : amplopGalat(kode, errors));
  const ALASAN = [{ field: "reason", code: "invalid", message: "Alasan wajib diisi, maksimal 500 karakter" }];

  async function bukaStatus(o: Partial<KlienAkunPasien>, tombol: string) {
    render(<PanelAkunPasien csrfToken="csrf" klien={klienUji(o)} />);
    cariEmail();
    fireEvent.click(await screen.findByRole("button", { name: tombol }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Laporan penyalahgunaan" } });
    fireEvent.click(within(dialog).getByRole("button", { name: tombol }));
    return dialog;
  }

  async function bukaAturUlang(aturUlangVerifikasi: KlienAkunPasien["aturUlangVerifikasi"]) {
    render(<PanelAkunPasien csrfToken="csrf" layananPelanggan klien={klienUji({ aturUlangVerifikasi })} />);
    cariEmail();
    fireEvent.click(await screen.findByRole("button", { name: "Atur ulang verifikasi WhatsApp" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Ponsel hilang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Kirim tautan konfirmasi" }));
    return dialog;
  }

  const periksaTautan = async (dialog: HTMLElement, judul: string, ada: boolean) => {
    const alert = (await within(dialog).findByText(judul)).closest<HTMLElement>("[role='alert']") ?? dialog;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    if (ada) {
      expect(within(alert).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toContain("/auth/login?return_to=");
      expect(alert.textContent).toContain("Sesi Anda berakhir");
    }
  };

  test.each(KASUS)("nonaktifkan gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const dialog = await bukaStatus({ nonaktifkan: () => Promise.resolve(galatAkunPasien(status, badan(kode), "nonaktifkan")) }, "Nonaktifkan akun");
    await periksaTautan(dialog, "Akun belum dinonaktifkan", ada);
  });

  test.each(KASUS)("aktifkan kembali gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const dialog = await bukaStatus(
      {
        cari: () => ok([akun({ status: "inactive", deactivation_state: "completed" })]),
        aktifkan: () => Promise.resolve(galatAkunPasien(status, badan(kode), "aktifkan")),
      },
      "Aktifkan kembali",
    );
    await periksaTautan(dialog, "Akun belum diaktifkan kembali", ada);
  });

  test.each(KASUS)("atur ulang verifikasi gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const dialog = await bukaAturUlang(() => Promise.resolve(galatAturUlang(status, badan(kode))));
    await periksaTautan(dialog, "Tautan belum dikirim", ada);
  });

  test("nonaktifkan 422 reason: pesan server di bawah isian alasan, tanpa Alert; 422 tanpa isian = galat server", async () => {
    const nonaktifkan = vi
      .fn<KlienAkunPasien["nonaktifkan"]>()
      .mockImplementationOnce(() => Promise.resolve(galatAkunPasien(422, badan(RC.dataTidakValid, ALASAN), "nonaktifkan")))
      .mockImplementationOnce(() => Promise.resolve(galatAkunPasien(422, badan(RC.dataTidakValid), "nonaktifkan")));
    const dialog = await bukaStatus({ nonaktifkan }, "Nonaktifkan akun");
    const isian = within(dialog).getByLabelText("Alasan (wajib)");
    expect(await within(dialog).findByText("Alasan wajib diisi, maksimal 500 karakter")).toBeTruthy();
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    expect(within(dialog).queryByText("Akun belum dinonaktifkan")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(dialog).findByText("Akun belum dinonaktifkan")).toBeTruthy();
    expect(within(dialog).queryByText("Alasan wajib diisi, maksimal 500 karakter")).toBeNull();
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });

  test("atur ulang 422 reason: pesan server di bawah isian alasan, tanpa Alert", async () => {
    const dialog = await bukaAturUlang(() => Promise.resolve(galatAturUlang(422, badan(RC.dataTidakValid, ALASAN))));
    expect(await within(dialog).findByText("Alasan wajib diisi, maksimal 500 karakter")).toBeTruthy();
    expect(within(dialog).getByLabelText("Alasan (wajib)").getAttribute("aria-invalid")).toBe("true");
    expect(within(dialog).queryByText("Tautan belum dikirim")).toBeNull();
  });

  test("klien: isian hanya untuk 422; status lain tanpa isian", () => {
    expect(galatAkunPasien(422, badan(RC.dataTidakValid, ALASAN)).isian).toEqual({ reason: "Alasan wajib diisi, maksimal 500 karakter" });
    expect(galatAturUlang(422, badan(RC.dataTidakValid, ALASAN)).isian).toEqual({ reason: "Alasan wajib diisi, maksimal 500 karakter" });
    expect(galatAkunPasien(401, badan(RC.belumLogin, ALASAN)).isian).toBeUndefined();
    expect(galatAturUlang(500, badan(null)).isian).toBeUndefined();
  });
});
