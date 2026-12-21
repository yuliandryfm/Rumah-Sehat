import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halamanKelola from "../../app/(terautentikasi)/kelola-hr/page.tsx";
import { buatKlienHr, galat, type AnggotaHr, type KlienHr } from "../../lib/hr/klien.ts";
import { PESAN_UNDANGAN_DIPROSES } from "../../lib/hr/model.ts";
import { GalatAkses } from "./GalatAkses.tsx";
import { KelolaHr } from "./KelolaHr.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));

const ID_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const ID_C = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";

const hr = (o: Partial<AnggotaHr> & Pick<AnggotaHr, "corporate_member_id">): AnggotaHr => ({
  email: "hr@perusahaan.example",
  full_name: "Sari",
  job_title: null,
  status: "active",
  is_self: false,
  role: "hr",
  ...o,
});
// Pemanggil (Sari) Super Admin HR: semua aksi pengelolaan tampil (CR-054 P2).
const DAFTAR: AnggotaHr[] = [
  hr({ corporate_member_id: ID_A, full_name: "Sari", is_self: true, role: "super_admin" }),
  hr({ corporate_member_id: ID_B, full_name: "Budi", email: "budi@perusahaan.example" }),
  hr({ corporate_member_id: ID_C, full_name: null, email: "rina@perusahaan.example", status: "pending_activation" }),
  hr({ corporate_member_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e", full_name: "Dewi", email: "dewi@perusahaan.example", status: "inactive" }),
];

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galat(status, kode === undefined ? {} : amplopGalat(kode)));

function klien(o: Partial<KlienHr> = {}): KlienHr {
  return {
    daftar: () => ok(DAFTAR),
    nonaktifkan: (id) => ok({ corporate_member_id: id, status: "inactive" as const, identity_provider_synced: true }),
    undang: () => ok({ status: "processing" }),
    ubahPeran: (id, role) => ok({ corporate_member_id: id, role }),
    ...o,
  };
}

afterEach(() => {
  cleanup();
});

describe("KelolaHr", () => {
  test("CR-039: judul halaman 'Tim HR' (bukan 'Kelola HR')", async () => {
    render(<KelolaHr csrfToken="t" klien={klien()} />);
    await screen.findByRole("table");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Tim HR");
    expect(document.body.textContent).not.toContain("Kelola HR");
  });

  test("daftar (Super Admin): peran dan status dengan teks, diri sendiri tanpa Nonaktifkan, nonaktif tanpa tombol, tombol Undang HR aktif", async () => {
    render(<KelolaHr csrfToken="t" klien={klien()} />);
    const tabel = await screen.findByRole("table");
    const baris = within(tabel).getAllByRole("row").slice(1) as [HTMLElement, HTMLElement, HTMLElement, HTMLElement];
    expect(baris).toHaveLength(4);
    expect(within(baris[0]).getByText("Sari (Anda)")).toBeDefined();
    expect(within(baris[0]).queryByRole("button", { name: /Nonaktifkan/ })).toBeNull();
    // Super Admin satu-satunya: tanpa tombol Mundur (pasti ditolak server), alasannya tampil sebagai teks.
    expect(within(baris[0]).queryByRole("button", { name: "Mundur dari Super Admin HR" })).toBeNull();
    expect(within(baris[0]).getByText(/Super Admin satu-satunya/)).toBeDefined();
    expect(within(baris[0]).getAllByText("Super Admin HR")).toHaveLength(2); // kolom layar lebar + lencana ponsel
    // Nama dan email satu sel dua baris (tanpa kolom Email terpisah).
    expect(within(tabel).getByRole("columnheader", { name: "Nama dan email" })).toBeDefined();
    expect(within(tabel).queryByRole("columnheader", { name: "Email" })).toBeNull();
    const selNama = within(baris[1]).getAllByRole("cell")[0];
    expect(selNama?.textContent).toMatch(/^Budibudi@perusahaan\.example/);
    // Ponsel: lencana peran dan status di sel nama; kolom Peran dan Status hanya untuk layar lebar (CSS < 600 px).
    expect(selNama?.querySelector(".kp-hr-lencana-ponsel")).not.toBeNull();
    for (const judul of ["Peran", "Status"]) {
      expect(within(tabel).getByRole("columnheader", { name: judul }).classList.contains("kp-hr-kolom-lebar")).toBe(true);
    }
    expect(within(baris[1]).getByRole("button", { name: "Nonaktifkan Budi" })).toBeDefined();
    expect(within(baris[1]).getByRole("button", { name: "Jadikan Super Admin Budi" })).toBeDefined();
    expect(within(baris[1]).getAllByText("HR")).toHaveLength(2); // kolom layar lebar + lencana ponsel
    expect(within(baris[2]).getAllByText("rina@perusahaan.example")).toHaveLength(1); // tanpa nama: email jadi nama tampil, tidak diulang
    expect(within(baris[2]).getAllByText("Menunggu aktivasi")).toHaveLength(2); // kolom layar lebar + lencana ponsel
    expect(within(baris[3]).getAllByText("Nonaktif")).toHaveLength(2); // kolom layar lebar + lencana ponsel
    expect(within(baris[3]).queryByRole("button")).toBeNull();
    const undang = screen.getByRole("button", { name: "Undang rekan HR" });
    expect(undang.hasAttribute("disabled")).toBe(false);
    expect(document.body.textContent).not.toMatch(/Belum tersedia: undangan HR baru/);
  });

  test("nonaktifkan: konfirmasi dampak, Batal mengembalikan fokus ke tombol pemicu dan tidak memanggil API", async () => {
    const nonaktifkan = vi.fn();
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan })} />);
    const tombol = await screen.findByRole("button", { name: "Nonaktifkan Budi" });
    tombol.focus();
    fireEvent.click(tombol);
    const grup = await screen.findByRole("alertdialog", { name: "Nonaktifkan Budi?" });
    await waitFor(() => { expect(document.activeElement).toBe(grup); });
    expect(within(grup).getByText(/tidak dapat masuk lagi/)).toBeDefined();
    fireEvent.click(within(grup).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(tombol);
    expect(nonaktifkan).not.toHaveBeenCalled();
  });

  test("nonaktifkan (Dialog, audit desain #13): Escape membatalkan tanpa API; selama permintaan berjalan Escape diabaikan", async () => {
    let selesai: (v: { ok: true; data: { corporate_member_id: string; status: "inactive"; identity_provider_synced: boolean } }) => void = () => undefined;
    const nonaktifkan = vi.fn(
      () => new Promise<{ ok: true; data: { corporate_member_id: string; status: "inactive"; identity_provider_synced: boolean } }>((r) => { selesai = r; }),
    );
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan })} />);
    const tombol = await screen.findByRole("button", { name: "Nonaktifkan Budi" });
    tombol.focus();
    fireEvent.click(tombol);
    fireEvent.keyDown(await screen.findByRole("alertdialog"), { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(tombol);
    expect(nonaktifkan).not.toHaveBeenCalled();
    fireEvent.click(tombol);
    const dlg = await screen.findByRole("alertdialog", { name: "Nonaktifkan Budi?" });
    expect(dlg.getAttribute("aria-modal")).toBe("true");
    fireEvent.click(within(dlg).getByRole("button", { name: "Nonaktifkan" }));
    fireEvent.keyDown(dlg, { key: "Escape" });
    expect(screen.getByRole("alertdialog")).toBe(dlg);
    expect(nonaktifkan).toHaveBeenCalledTimes(1);
    selesai({ ok: true, data: { corporate_member_id: ID_B, status: "inactive", identity_provider_synced: true } });
    expect(await screen.findByText("Budi dinonaktifkan dan tidak dapat masuk lagi.")).toBeDefined();
  });

  test("nonaktifkan berhasil: memanggil API dengan ID anggota, memuat ulang daftar, mengumumkan hasil", async () => {
    let sudah = false;
    const nonaktifkan = vi.fn((id: string) => {
      sudah = true;
      return ok({ corporate_member_id: id, status: "inactive" as const, identity_provider_synced: true });
    });
    const daftar = vi.fn(() =>
      ok(DAFTAR.map((a) => (sudah && a.corporate_member_id === ID_B ? { ...a, status: "inactive" as const } : a))),
    );
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan, daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    const grup = await screen.findByRole("alertdialog");
    fireEvent.click(within(grup).getByRole("button", { name: "Nonaktifkan" }));
    expect(await screen.findByText("Budi dinonaktifkan dan tidak dapat masuk lagi.")).toBeDefined();
    expect(nonaktifkan).toHaveBeenCalledWith(ID_B);
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("button", { name: "Nonaktifkan Budi" })).toBeNull();
  });

  test("identity_provider_synced=false: pesan jujur bahwa sesi diakhiri menyusul", async () => {
    const nonaktifkan = (id: string) => ok({ corporate_member_id: id, status: "inactive" as const, identity_provider_synced: false });
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
    expect(await screen.findByText(/Akses sudah ditutup; sesi masuknya diakhiri menyusul/)).toBeDefined();
  });

  test("negatif: HR aktif terakhir (409 3105) → galat tampil, daftar tetap, tidak ada pesan berhasil", async () => {
    const nonaktifkan = () => gagal(409, RC.hrAktifTerakhir);
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Tidak dapat dinonaktifkan");
    expect(alert.textContent).toContain("HR aktif terakhir tidak dapat dinonaktifkan.");
    expect(screen.queryByText("Berhasil")).toBeNull();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(screen.getByRole("button", { name: "Nonaktifkan Budi" })).toBeDefined();
  });

  test("negatif: 409 3101 (diri sendiri) dan 3005 (sudah nonaktif) punya pesan sendiri; 3005 memuat ulang daftar", async () => {
    const daftar = vi.fn(() => ok(DAFTAR));
    const kode = [RC.aksiAkunSendiri, RC.konflikStatus];
    const pesan = ["Anda tidak dapat menonaktifkan akun Anda sendiri.", "Akun HR ini sudah nonaktif."];
    for (const [i, k] of kode.entries()) {
      render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan: () => gagal(409, k), daftar })} />);
      fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
      fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
      expect((await screen.findByRole("alert")).textContent).toContain(pesan[i]);
      cleanup();
    }
    // 2 render awal + 1 muat ulang pada 3005.
    expect(daftar).toHaveBeenCalledTimes(3);
  });

  test("negatif: 404 (anggota perusahaan lain/tidak ada) → 'Data tidak ditemukan' tanpa membocorkan alasan", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan: () => gagal(404, RC.tidakDitemukan) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Data tidak ditemukan.");
    expect(document.body.textContent).not.toMatch(/perusahaan lain|bukan milik/i);
  });

  test("negatif: sesi dicabut atau akun dinonaktifkan HR lain saat aksi (401 2004) → layar akun nonaktif", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan: () => gagal(401, RC.akunNonaktif) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Akun nonaktif" })).toBeDefined();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("negatif: 403 2005 (CSRF/Origin ditolak BFF) saat aksi → pesan muat ulang, bukan layar perusahaan belum aktif", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ nonaktifkan: () => gagal(403, RC.csrfDitolak) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Nonaktifkan" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Permintaan tidak dapat diverifikasi");
    expect(screen.queryByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeNull();
    expect(screen.getByRole("table")).toBeDefined();
  });

  test("403 saat memuat → layar akses ditolak; 503 → pesan galat dan tabel tidak tampil", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => gagal(403) })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeDefined();
    cleanup();
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => gagal(503) })} />);
    expect((await screen.findByText("Daftar HR tidak dapat dimuat"))).toBeDefined();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("Undang HR (US-1904 AC2)", () => {
  const EMAIL = "hr.baru@perusahaan.example";
  const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
  beforeEach(() => {
    for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
  });
  afterEach(() => {
    for (const s of Object.values(konsol)) s.mockReset();
  });

  async function isiDanKirim(email: string) {
    fireEvent.click(await screen.findByRole("button", { name: "Undang rekan HR" }));
    const kolom = await screen.findByLabelText("Email HR yang diundang");
    fireEvent.change(kolom, { target: { value: email } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim undangan" }));
  }

  test("sukses: memanggil API dengan email, pesan tetap, formulir tertutup, daftar dimuat ulang", async () => {
    const undang = vi.fn(() => ok({ status: "processing" }));
    const daftar = vi.fn(() => ok(DAFTAR));
    render(<KelolaHr csrfToken="t" klien={klien({ undang, daftar })} />);
    await isiDanKirim(`  ${EMAIL} `);
    expect(await screen.findByText(PESAN_UNDANGAN_DIPROSES)).toBeDefined();
    expect(undang).toHaveBeenCalledWith(EMAIL);
    expect(daftar).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("form")).toBeNull();
    expect(document.body.textContent).not.toContain(EMAIL);
    expect(screen.getByText("Undangan diproses")).toBeDefined();
  });

  test("anti-enumerasi: dua jawaban 202 identik (email baru vs terpakai) menghasilkan DOM identik", async () => {
    const hasil: string[] = [];
    for (const email of ["baru@perusahaan.example", "hr@perusahaan.example"]) {
      const { container } = render(<KelolaHr csrfToken="t" klien={klien({ undang: () => ok({ status: "processing" }) })} />);
      await isiDanKirim(email);
      await screen.findByText(PESAN_UNDANGAN_DIPROSES);
      const salinan = container.cloneNode(true) as HTMLElement;
      hasil.push(salinan.innerHTML);
      cleanup();
    }
    expect(hasil[0]).toBe(hasil[1]);
    expect(hasil[0]).not.toContain("baru@perusahaan.example");
    expect(PESAN_UNDANGAN_DIPROSES).not.toMatch(/sudah (terdaftar|dipakai)/i);
  });

  test("validasi klien: email kosong atau salah bentuk → galat terhubung aria-describedby, API tidak dipanggil", async () => {
    const undang = vi.fn();
    render(<KelolaHr csrfToken="t" klien={klien({ undang })} />);
    await isiDanKirim("bukan-email");
    const kolom = screen.getByLabelText("Email HR yang diundang");
    await waitFor(() => { expect(kolom.getAttribute("aria-invalid")).toBe("true"); });
    const idGalat = kolom.getAttribute("aria-describedby") ?? "";
    expect(idGalat.split(" ").some((i) => document.getElementById(i)?.textContent.includes("email yang valid"))).toBe(true);
    expect(undang).not.toHaveBeenCalled();
    fireEvent.change(kolom, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim undangan" }));
    expect(undang).not.toHaveBeenCalled();
  });

  test("422 dari server → galat pada isian, formulir tetap terbuka", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(422, RC.dataTidakValid) })} />);
    await isiDanKirim(EMAIL);
    const kolom = await screen.findByLabelText("Email HR yang diundang");
    await waitFor(() => { expect(kolom.getAttribute("aria-invalid")).toBe("true"); });
    expect(document.body.textContent).toContain("Email tidak valid. Periksa penulisan email");
    expect(screen.queryByText(PESAN_UNDANGAN_DIPROSES)).toBeNull();
  });

  test("403 2005 (CSRF) → pesan muat ulang, bukan layar perusahaan belum aktif, tanpa pesan sukses", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(403, RC.csrfDitolak) })} />);
    await isiDanKirim(EMAIL);
    expect((await screen.findByRole("alert")).textContent).toContain("Permintaan tidak dapat diverifikasi");
    expect(screen.queryByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeNull();
    expect(screen.queryByText(PESAN_UNDANGAN_DIPROSES)).toBeNull();
  });

  test("401 2004 → layar akun nonaktif; 401 lain → alihkan ke login", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(401, RC.akunNonaktif) })} />);
    await isiDanKirim(EMAIL);
    expect(await screen.findByRole("heading", { level: 1, name: "Akun nonaktif" })).toBeDefined();
    cleanup();
    const arahkan = vi.fn();
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(401, RC.belumLogin) })} arahkan={arahkan} />);
    await isiDanKirim(EMAIL);
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith("/auth/login"); });
  });

  test("401 2007 (aktivasi sedang diproses, KEPUTUSAN-855) → layar khusus, tidak dialihkan ke login (TD-211)", async () => {
    const arahkan = vi.fn();
    const daftar = vi.fn(() => gagal(401, RC.aktivasiDiproses));
    render(<KelolaHr csrfToken="t" klien={klien({ daftar })} arahkan={arahkan} />);
    const judul = await screen.findByRole("heading", { level: 1, name: "Aktivasi akun belum selesai" });
    const bagian = judul.closest("section");
    if (bagian === null) throw new Error("layar tanpa <section>");
    expect(bagian.getAttribute("aria-labelledby")).toBe(judul.id);
    expect(within(bagian).getByText(/Aktivasi akun Anda belum selesai. Coba lagi nanti; bila tetap muncul, hubungi admin perusahaan Anda./)).toBeDefined();
    expect(within(bagian).getByRole("button", { name: "Coba lagi" })).toBeDefined();
    // KEPUTUSAN-859: tanpa janji waktu (akun yang tertolak masa berlaku tautan tidak pulih sendiri).
    expect(bagian.textContent).not.toMatch(/menit|detik/);
    // Beri kesempatan efek berjalan: pengalihan otomatis tidak boleh terjadi.
    await new Promise((r) => setTimeout(r, 50));
    expect(arahkan).not.toHaveBeenCalled();
    expect(screen.queryByRole("heading", { level: 1, name: "Sesi berakhir" })).toBeNull();
    expect(daftar).toHaveBeenCalledTimes(1);
  });

  test("layar aktivasi diproses: Coba lagi memuat ulang, bukan mengalihkan ke login", () => {
    const arahkan = vi.fn();
    const muatUlang = vi.fn();
    render(<GalatAkses galat={{ ok: false, status: 401, kode: RC.aktivasiDiproses, pesan: "" }} arahkan={arahkan} muatUlang={muatUlang} />);
    fireEvent.click(screen.getByRole("button", { name: "Coba lagi" }));
    expect(muatUlang).toHaveBeenCalledTimes(1);
    expect(arahkan).not.toHaveBeenCalled();
  });

  test("403 saat undang (peran baru dicabut, CR-054 P2) → pesan Super Admin dan daftar dimuat ulang; 503 → alert; email tidak di console", async () => {
    const daftar = vi.fn(() => ok(DAFTAR));
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(403, RC.tidakDiizinkan), daftar })} />);
    await isiDanKirim(EMAIL);
    expect((await screen.findByRole("alert")).textContent).toContain("Hanya Super Admin HR yang dapat melakukan ini");
    expect(screen.queryByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeNull();
    expect(daftar).toHaveBeenCalledTimes(2);
    cleanup();
    render(<KelolaHr csrfToken="t" klien={klien({ undang: () => gagal(503) })} />);
    await isiDanKirim(EMAIL);
    expect((await screen.findByRole("alert")).textContent).toContain("Layanan sedang tidak tersedia");
    for (const s of Object.values(konsol)) expect(JSON.stringify(s.mock.calls)).not.toContain("perusahaan.example");
  });

  test("Batal menutup formulir tanpa memanggil API dan mengosongkan isian", async () => {
    const undang = vi.fn();
    render(<KelolaHr csrfToken="t" klien={klien({ undang })} />);
    await isiDanKirim("bukan-email");
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(screen.queryByLabelText("Email HR yang diundang")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Undang rekan HR" }));
    expect((await screen.findByLabelText<HTMLInputElement>("Email HR yang diundang")).value).toBe("");
    expect(undang).not.toHaveBeenCalled();
  });

  test("klien: POST /bff/v1/corporate/member-invitations dengan body email dan X-CSRF-Token; 202 diterima", async () => {
    const dipanggil: Request[] = [];
    const badan: string[] = [];
    const fetchTiruan = vi.fn(async (r: Request) => {
      dipanggil.push(r);
      badan.push(await r.clone().text());
      return new Response(JSON.stringify(amplop({ status: "processing" })), {
        status: 202,
        headers: { "content-type": "application/json" },
      });
    });
    const api = buatKlienHr("csrf-uji", { basis: "http://localhost/bff", fetch: fetchTiruan as unknown as typeof fetch });
    const h = await api.undang(EMAIL);
    expect(h).toEqual({ ok: true, data: { status: "processing" } });
    expect(dipanggil[0]?.method).toBe("POST");
    expect(dipanggil[0]?.url).toBe("http://localhost/bff/v1/corporate/member-invitations");
    expect(dipanggil[0]?.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(JSON.parse(badan[0] ?? "{}")).toEqual({ email: EMAIL, make_super_admin: false });
  });
});

describe("klien HR", () => {
  const respons = (status: number, badan: unknown) =>
    new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } });

  test("memanggil /bff/v1/corporate/members dengan X-CSRF-Token; deactivate memakai POST dan ID di path", async () => {
    const dipanggil: Request[] = [];
    const fetchTiruan = vi.fn((r: Request) => {
      dipanggil.push(r);
      return Promise.resolve(
        r.method === "GET"
          ? respons(200, amplopDaftar(DAFTAR))
          : respons(200, amplop({ corporate_member_id: ID_B, status: "inactive", identity_provider_synced: true })),
      );
    });
    const api = buatKlienHr("csrf-uji", { basis: "http://localhost/bff", fetch: fetchTiruan as unknown as typeof fetch });
    const d = await api.daftar();
    expect(d.ok && d.data.length).toBe(4);
    const n = await api.nonaktifkan(ID_B);
    expect(n.ok).toBe(true);
    expect(dipanggil[0]?.url).toBe("http://localhost/bff/v1/corporate/members");
    expect(dipanggil[1]?.method).toBe("POST");
    expect(dipanggil[1]?.url).toBe(`http://localhost/bff/v1/corporate/members/${ID_B}/deactivate`);
    expect(dipanggil.every((r) => r.headers.get("x-csrf-token") === "csrf-uji")).toBe(true);
  });

  test("galat jaringan → 503 tanpa membocorkan isi galat; teks dipilih dari kode, bukan dari isi respons", async () => {
    const api = buatKlienHr("t", { basis: "http://localhost/bff", fetch: (() => Promise.reject(new Error("ECONNREFUSED 10.0.0.5"))) as unknown as typeof fetch });
    const h = await api.daftar();
    expect(h).toMatchObject({ ok: false, status: 503 });
    expect(JSON.stringify(h)).not.toContain("10.0.0.5");
    expect(galat(409, amplopGalat(RC.hrAktifTerakhir, undefined, "<script>x</script>")).pesan).toBe("HR aktif terakhir tidak dapat dinonaktifkan.");
    expect(galat(418, {}).pesan).toBe("Permintaan gagal. Coba lagi.");
  });
});

describe("halaman", () => {
  test("rute Beranda dan Tim HR mengekspor halaman server (tanpa sesi → login lewat wajibSesi)", () => {
    expect(typeof halamanKelola.default).toBe("function");
  });
});

describe("Super Admin HR (CR-054 P2, KEPUTUSAN-1587)", () => {
  const BIASA: AnggotaHr[] = DAFTAR.map((a) => (a.is_self ? { ...a, role: "hr" as const } : a.corporate_member_id === ID_B ? { ...a, role: "super_admin" as const } : a));

  test("HR biasa: tanpa tombol Undang, tanpa kolom Aksi dan tombol apa pun di tabel; info siapa pengelola; peran tetap terlihat", async () => {
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => ok(BIASA) })} />);
    const tabel = await screen.findByRole("table");
    expect(screen.queryByRole("button", { name: "Undang rekan HR" })).toBeNull();
    expect(within(tabel).queryAllByRole("button")).toHaveLength(0);
    expect(within(tabel).queryByRole("columnheader", { name: "Aksi" })).toBeNull();
    expect(screen.getByText("Tim HR dikelola Super Admin HR")).toBeDefined();
    const budi = within(tabel).getByText("Budi").closest("tr");
    if (budi === null) throw new Error("baris Budi tidak ada");
    expect(within(budi).getAllByText("Super Admin HR")).toHaveLength(2); // kolom layar lebar + lencana ponsel
  });

  test("perusahaan tanpa Super Admin HR aktif (keadaan sah): daftar tetap tampil tanpa aksi, peringatan menggantikan info pengelola", async () => {
    const TANPA_SA: AnggotaHr[] = DAFTAR.map((a) => ({ ...a, role: "hr" as const }));
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => ok(TANPA_SA) })} />);
    const tabel = await screen.findByRole("table");
    expect(within(tabel).getByText("Budi")).toBeDefined();
    expect(within(tabel).queryAllByRole("button")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Undang rekan HR" })).toBeNull();
    expect(screen.getByText("Belum ada Super Admin HR aktif")).toBeDefined();
    expect(screen.queryByText("Tim HR dikelola Super Admin HR")).toBeNull();
  });

  test("jadikan Super Admin: konfirmasi, memanggil PUT peran dengan super_admin, memuat ulang, mengumumkan hasil", async () => {
    const ubahPeran = vi.fn((id: string, role: "hr" | "super_admin") => ok({ corporate_member_id: id, role }));
    const daftar = vi.fn(() => ok(DAFTAR));
    render(<KelolaHr csrfToken="t" klien={klien({ ubahPeran, daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Jadikan Super Admin Budi" }));
    const dlg = await screen.findByRole("alertdialog", { name: "Jadikan Budi Super Admin HR?" });
    expect(within(dlg).getByText(/mengubah alamat dan telepon kantor/)).toBeDefined();
    // Usulan KEPUTUSAN-1970: dialog memberi tahu bahwa semua HR aktif menerima email perubahan peran.
    expect(within(dlg).getByText(/Semua HR aktif perusahaan akan menerima email pemberitahuan perubahan peran ini/)).toBeDefined();
    fireEvent.click(within(dlg).getByRole("button", { name: "Jadikan Super Admin" }));
    expect(await screen.findByText("Budi kini Super Admin HR.")).toBeDefined();
    expect(ubahPeran).toHaveBeenCalledWith(ID_B, "super_admin");
    expect(daftar).toHaveBeenCalledTimes(2);
  });

  test("cabut Super Admin HR lain memanggil PUT peran hr; Batal tidak memanggil API", async () => {
    const lain = DAFTAR.map((a) => (a.corporate_member_id === ID_B ? { ...a, role: "super_admin" as const } : a));
    const ubahPeran = vi.fn((id: string, role: "hr" | "super_admin") => ok({ corporate_member_id: id, role }));
    render(<KelolaHr csrfToken="t" klien={klien({ ubahPeran, daftar: () => ok(lain) })} />);
    const tombol = await screen.findByRole("button", { name: "Cabut Super Admin Budi" });
    fireEvent.click(tombol);
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Batal" }));
    expect(ubahPeran).not.toHaveBeenCalled();
    fireEvent.click(tombol);
    const dlg = await screen.findByRole("alertdialog", { name: "Cabut peran Super Admin Budi?" });
    expect(within(dlg).getByText(/Semua HR aktif perusahaan akan menerima email pemberitahuan/)).toBeDefined();
    fireEvent.click(within(dlg).getByRole("button", { name: "Cabut peran" }));
    expect(await screen.findByText(/Peran Super Admin Budi dicabut/)).toBeDefined();
    expect(ubahPeran).toHaveBeenCalledWith(ID_B, "hr");
  });

  test("mundur ditawarkan bila ada Super Admin aktif lain; Super Admin undangan yang belum aktivasi tidak dihitung", async () => {
    const DUA_SA = DAFTAR.map((a) => (a.corporate_member_id === ID_B ? { ...a, role: "super_admin" as const } : a));
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => ok(DUA_SA) })} />);
    expect(await screen.findByRole("button", { name: "Mundur dari Super Admin HR" })).toBeDefined();
    cleanup();
    const SA_UNDANGAN = DAFTAR.map((a) => (a.corporate_member_id === ID_C ? { ...a, role: "super_admin" as const } : a));
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => ok(SA_UNDANGAN) })} />);
    await screen.findByRole("table");
    expect(screen.queryByRole("button", { name: "Mundur dari Super Admin HR" })).toBeNull();
    expect(screen.getByText(/Super Admin satu-satunya/)).toBeDefined();
  });

  test("negatif: balapan, Super Admin lain dicabut sesaat sebelumnya → mundur ditolak 409 3134, pesan jelas, tanpa pesan berhasil", async () => {
    const DUA_SA = DAFTAR.map((a) => (a.corporate_member_id === ID_B ? { ...a, role: "super_admin" as const } : a));
    render(<KelolaHr csrfToken="t" klien={klien({ daftar: () => ok(DUA_SA), ubahPeran: () => gagal(409, RC.superAdminHrTerakhir) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Mundur dari Super Admin HR" }));
    const dlg = await screen.findByRole("alertdialog", { name: "Mundur dari Super Admin HR?" });
    expect(within(dlg).getByText(/Semua HR aktif perusahaan akan menerima email pemberitahuan/)).toBeDefined();
    fireEvent.click(within(dlg).getByRole("button", { name: "Mundur" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Tidak dapat mundur dari Super Admin HR");
    expect(alert.textContent).toContain("minimal satu Super Admin HR aktif");
    expect(screen.queryByText("Berhasil")).toBeNull();
  });

  test("negatif: 403 saat ubah peran (peran pemanggil baru dicabut) → pesan, daftar dimuat ulang, bukan layar perusahaan belum aktif", async () => {
    const daftar = vi.fn(() => ok(DAFTAR));
    render(<KelolaHr csrfToken="t" klien={klien({ ubahPeran: () => gagal(403, RC.tidakDiizinkan), daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Jadikan Super Admin Budi" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Jadikan Super Admin" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Hanya Super Admin HR yang dapat melakukan ini");
    expect(screen.queryByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeNull();
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(2); });
  });

  test("undang dengan centang 'Jadikan Super Admin HR' → undang(email, true); tanpa centang → undang(email)", async () => {
    const undang = vi.fn(() => ok({ status: "processing" }));
    render(<KelolaHr csrfToken="t" klien={klien({ undang })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Undang rekan HR" }));
    const kotak = await screen.findByRole("checkbox", { name: "Jadikan Super Admin HR" });
    expect((kotak as HTMLInputElement).checked).toBe(false);
    fireEvent.click(kotak);
    fireEvent.change(screen.getByLabelText("Email HR yang diundang"), { target: { value: "sa@perusahaan.example" } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim undangan" }));
    expect(await screen.findByText(PESAN_UNDANGAN_DIPROSES)).toBeDefined();
    expect(undang).toHaveBeenCalledWith("sa@perusahaan.example", true);
  });

  test("klien: PUT /bff/v1/corporate/members/{id}/role dengan body role dan X-CSRF-Token; undang mengirim make_super_admin", async () => {
    const dipanggil: Request[] = [];
    const badan: string[] = [];
    const fetchTiruan = vi.fn(async (r: Request) => {
      dipanggil.push(r);
      badan.push(await r.clone().text());
      return new Response(JSON.stringify(amplop(r.method === "PUT" ? { corporate_member_id: ID_B, role: "super_admin" } : { status: "processing" })), {
        status: r.method === "PUT" ? 200 : 202,
        headers: { "content-type": "application/json" },
      });
    });
    const api = buatKlienHr("csrf-uji", { basis: "http://localhost/bff", fetch: fetchTiruan as unknown as typeof fetch });
    expect(await api.ubahPeran(ID_B, "super_admin")).toEqual({ ok: true, data: { corporate_member_id: ID_B, role: "super_admin" } });
    await api.undang("x@perusahaan.example", true);
    expect(dipanggil[0]?.method).toBe("PUT");
    expect(dipanggil[0]?.url).toBe(`http://localhost/bff/v1/corporate/members/${ID_B}/role`);
    expect(dipanggil[0]?.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(JSON.parse(badan[0] ?? "{}")).toEqual({ role: "super_admin" });
    expect(JSON.parse(badan[1] ?? "{}")).toEqual({ email: "x@perusahaan.example", make_super_admin: true });
    expect(galat(409, amplopGalat(RC.superAdminHrTerakhir)).pesan).toContain("minimal satu Super Admin HR aktif");
  });
});
