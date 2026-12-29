// trace: TD-2814 (pesan 401 Back Office diseragamkan lewat PesanGalat bersama; pola TD-322 bo29)
import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { galatAdmin } from "../lib/admin/klien.ts";
import { galatAkunPasien, type KlienAkunPasien } from "../lib/akun-pasien/klien.ts";
import { galatAudit } from "../lib/audit/klien.ts";
import { galat as galatCms } from "../lib/cms/klien.ts";
import { galatDaftarPerusahaan } from "../lib/daftar-perusahaan/klien.ts";
import { galatDataPerusahaan } from "../lib/data-perusahaan/klien.ts";
import { galat as galatHakSubjek } from "../lib/hak-subjek/klien.ts";
import { galatIntegrasi } from "../lib/integrasi-rekanan/klien.ts";
import { galatFaktur } from "../lib/invoice/faktur.ts";
import { galatInvoice } from "../lib/invoice/klien.ts";
import { galatKatalog } from "../lib/katalog/klien.ts";
import { galat as galatKeluhan } from "../lib/keluhan/klien.ts";
import { galatKeuangan } from "../lib/keuangan-rekanan/klien.ts";
import { galatLaporan } from "../lib/laporan-transaksi/klien.ts";
import { galatMutasi } from "../lib/mutasi/klien.ts";
import { galatParameter } from "../lib/parameter-bisnis/klien.ts";
import { galatPemulihan } from "../lib/pemulihan/klien.ts";
import { galatPendaftaran } from "../lib/pendaftaran-rekanan/klien.ts";
import { galatPenyelesaian } from "../lib/penyelesaian/klien.ts";
import { galatPerusahaan } from "../lib/perusahaan/klien.ts";
import { galatPesanan } from "../lib/pesanan-korporat/klien.ts";
import { galatRefund, type KlienRefund } from "../lib/refund-pasien/klien.ts";
import { galatRekonsiliasi } from "../lib/rekonsiliasi/klien.ts";
import { PESAN_SESI_BERAKHIR, perluMasukLagi, tautanMasukLagi } from "../lib/sesi.ts";
import { galatTindakLanjut } from "../lib/tindak-lanjut-refund/klien.ts";
import { galatNakes } from "../lib/verifikasi-nakes/klien.ts";
import { galat as galatVerifikasi } from "../lib/verifikasi/klien.ts";
import { PesanGalat } from "./PesanGalat.tsx";
import { PanelAkunPasien } from "./akun-pasien/PanelAkunPasien.tsx";
import { AntreanRefund } from "./refund-pasien/AntreanRefund.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

const TAUTAN = "/auth/login?return_to=%2F";
const belumLogin = () => amplopGalat(RC.belumLogin, undefined, "x");

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error") };
beforeAll(() => {
  document.documentElement.lang = "id";
});
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

describe("pembantu sesi bersama (TD-2814)", () => {
  test("perluMasukLagi: 401 atau kode belumLogin; status/kode lain tidak", () => {
    expect(perluMasukLagi({ status: 401 })).toBe(true);
    expect(perluMasukLagi({ status: 401, kode: null })).toBe(true);
    expect(perluMasukLagi({ status: 0, kode: RC.belumLogin })).toBe(true);
    // Negatif: 403 tidak diizinkan, 403 CSRF, 500, 503, dan galat jaringan (status 0 tanpa kode) bukan sesi berakhir.
    expect(perluMasukLagi({ status: 403, kode: RC.tidakDiizinkan })).toBe(false);
    expect(perluMasukLagi({ status: 500, kode: null })).toBe(false);
    expect(perluMasukLagi({ status: 503 })).toBe(false);
    expect(perluMasukLagi({ status: 0, kode: null })).toBe(false);
  });

  test("tautanMasukLagi: ke /auth/login dengan jalur sekarang sebagai return_to (tanpa query)", () => {
    window.history.pushState({}, "", "/mutasi-bank?tab=rahasia");
    expect(tautanMasukLagi()).toBe("/auth/login?return_to=%2Fmutasi-bank");
    window.history.pushState({}, "", "/");
    expect(tautanMasukLagi()).toBe(TAUTAN);
  });

  test("PesanGalat: 401 = pesan + keterangan + tautan Masuk lagi; 403 dan 500 tanpa tautan", () => {
    const { rerender } = render(
      <div role="alert">
        <PesanGalat galat={{ status: 401, kode: RC.belumLogin, pesan: PESAN_SESI_BERAKHIR }}> Keterangan tambahan.</PesanGalat>
      </div>,
    );
    const wadah = screen.getByRole("alert");
    expect(wadah.textContent).toBe(`${PESAN_SESI_BERAKHIR} Keterangan tambahan.Masuk lagi`);
    expect(within(wadah).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe(TAUTAN);
    rerender(
      <div role="alert">
        <PesanGalat galat={{ status: 403, kode: RC.tidakDiizinkan, pesan: "Akses ditolak." }} />
      </div>,
    );
    expect(screen.queryByRole("link", { name: "Masuk lagi" })).toBeNull();
    rerender(
      <div role="alert">
        <PesanGalat galat={{ status: 500, pesan: "Galat sistem." }} />
      </div>,
    );
    expect(screen.queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });
});

describe("semua klien Back Office memakai teks 401 bersama (TD-2814)", () => {
  const galatKlien: readonly [string, (status: number, badan: unknown) => { status: number; pesan: string }][] = [
    ["admin", galatAdmin],
    ["akun-pasien", (s, b) => galatAkunPasien(s, b)],
    ["audit", galatAudit],
    ["cms", galatCms],
    ["daftar-perusahaan", galatDaftarPerusahaan],
    ["data-perusahaan", galatDataPerusahaan],
    ["hak-subjek", galatHakSubjek],
    ["integrasi-rekanan", galatIntegrasi],
    ["invoice", galatInvoice],
    ["invoice/faktur", (s, b) => galatFaktur("catat", s, b)],
    ["katalog", galatKatalog],
    ["keluhan", galatKeluhan],
    ["keuangan-rekanan", galatKeuangan],
    ["laporan-transaksi", galatLaporan],
    ["mutasi", galatMutasi],
    ["parameter-bisnis", galatParameter],
    ["pemulihan", (s, b) => galatPemulihan(s, b)],
    ["pendaftaran-rekanan", galatPendaftaran],
    ["penyelesaian", galatPenyelesaian],
    ["perusahaan", galatPerusahaan],
    ["pesanan-korporat", (s, b) => galatPesanan(s, b)],
    ["refund-pasien", galatRefund],
    ["rekonsiliasi", galatRekonsiliasi],
    ["tindak-lanjut-refund", galatTindakLanjut],
    ["verifikasi-nakes", galatNakes],
    ["verifikasi", galatVerifikasi],
  ];

  test.each(galatKlien)("%s: 401 belumLogin = PESAN_SESI_BERAKHIR dan perlu tautan Masuk lagi", (_nama, f) => {
    const g = f(401, belumLogin());
    expect(g.pesan).toBe(PESAN_SESI_BERAKHIR);
    expect(perluMasukLagi(g)).toBe(true);
    // Negatif: 403 tidak memakai teks sesi berakhir dan tidak meminta masuk lagi.
    const t = f(403, amplopGalat(RC.tidakDiizinkan));
    expect(t.pesan).not.toBe(PESAN_SESI_BERAKHIR);
    expect(perluMasukLagi(t)).toBe(false);
  });
});

describe("contoh layar: Alert galat 401 memuat tautan Masuk lagi (TD-2814)", () => {
  test("daftar (Refund pasien) 401: tautan Masuk lagi di Alert muat", async () => {
    const klien: KlienRefund = { daftar: () => Promise.resolve(galatRefund(401, belumLogin())) };
    render(<AntreanRefund csrfToken="c" klien={klien} />);
    const pesan = await screen.findByText(/Sesi Anda berakhir/);
    const wadah = pesan.closest<HTMLElement>("[role='alert']") ?? document.body;
    expect(within(wadah).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe(TAUTAN);
  });

  test("dialog aksi (Akun pasien, galat disimpan sebagai objek, bukan teks) 401: tautan Masuk lagi; 409 tanpa tautan", async () => {
    const akun = {
      account_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
      email: "pasien.sintetis@contoh.id",
      full_name: "Pasien Sintetis",
      status: "active",
      status_changed_at: "2026-12-14T03:00:00Z",
      registered_at: "2026-11-20T08:15:00Z",
      anonymized: false,
      deactivation_state: null,
      factor_reset: { state: "none", requested_at: null, expires_at: null },
    };
    let hasil = galatAkunPasien(401, belumLogin(), "nonaktifkan");
    const klien = {
      cari: () => Promise.resolve({ ok: true as const, data: [akun] }),
      nonaktifkan: () => Promise.resolve(hasil),
      aktifkan: () => Promise.resolve(hasil),
      aturUlangVerifikasi: () => Promise.resolve(hasil),
    } as unknown as KlienAkunPasien;
    render(<PanelAkunPasien csrfToken="csrf" klien={klien} />);
    fireEvent.change(screen.getByLabelText(/Email akun pasien/), { target: { value: akun.email } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    fireEvent.click(await screen.findByRole("button", { name: "Nonaktifkan akun" }));
    const dialog = screen.getByRole("alertdialog", { name: "Nonaktifkan akun Pasien Sintetis?" });
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Laporan penyalahgunaan" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan akun" }));
    expect(await within(dialog).findByText(/Sesi Anda berakhir/)).toBeTruthy();
    expect(within(dialog).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe(TAUTAN);
    // Negatif: galat lain (503) di dialog yang sama tidak menampilkan tautan.
    hasil = galatAkunPasien(503, null, "nonaktifkan");
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan akun" }));
    await within(dialog).findByText(/tidak tersedia/);
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });
});
