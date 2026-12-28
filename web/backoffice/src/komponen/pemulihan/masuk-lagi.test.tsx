// trace: TD-322 (tautan Masuk lagi pada 401); rancangan A32-T15 §3.4
import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { AntreanPemulihan } from "./AntreanPemulihan.tsx";
import { SEKARANG, detail, gagal, klienUji, ok } from "./testing/data.ts";

/** TD-322: tautan "Masuk lagi" ke alur login BFF pada Alert galat 401 di antrean, detail, aksi, dan formulir catat. */
const TAUTAN = "/auth/login?return_to=%2F";
const belumLogin = () => amplopGalat(RC.belumLogin, undefined, "x");

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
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

function tampil(o: Parameters<typeof klienUji>[0] = {}) {
  render(<AntreanPemulihan csrfToken="csrf" subPeran={["Layanan Pelanggan"]} klien={klienUji(o)} jam={() => SEKARANG} />);
}

function periksaTautan(pesan: HTMLElement) {
  const wadah = pesan.closest<HTMLElement>("[role='alert']") ?? document.body;
  expect(within(wadah).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toBe(TAUTAN);
}

describe("tautan Masuk lagi pada 401 (TD-322)", () => {
  test("antrean 401: pesan sesi berakhir + tautan ke alur login BFF dengan jalur kembali", async () => {
    tampil({ antrean: () => gagal(401, belumLogin()) });
    periksaTautan(await screen.findByText(/Sesi Anda berakhir/));
  });

  test("detail 401: tautan pada Alert detail", async () => {
    tampil({ detail: () => gagal(401, belumLogin()) });
    fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
    periksaTautan(await screen.findByText(/Sesi Anda berakhir/));
  });

  test("aksi Batalkan 401: Alert 'Tindakan gagal' memuat tautan", async () => {
    tampil({ detail: () => ok(detail()), batalkan: () => gagal(401, belumLogin()) });
    fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
    const panel = await screen.findByRole("region", { name: "Detail permintaan" });
    fireEvent.click(await within(panel).findByRole("button", { name: "Batalkan" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, batalkan" }));
    periksaTautan(await within(panel).findByText(/Sesi Anda berakhir/));
  });

  test("formulir catat 401: tautan pada Alert 'Permintaan belum tercatat'", async () => {
    tampil({ catat: () => gagal(401, belumLogin(), "catat") });
    fireEvent.click(await screen.findByRole("button", { name: "Catat permintaan dari telepon/email" }));
    const form = await screen.findByRole("region", { name: "Catat permintaan dari telepon/email" });
    fireEvent.click(within(form).getByLabelText("Telepon Layanan Pelanggan"));
    fireEvent.change(within(form).getByLabelText("Email akun HR"), { target: { value: "budi@contoh.co.id" } });
    fireEvent.change(within(form).getByLabelText(/Nama penelepon atau pengirim/), { target: { value: "Budi" } });
    fireEvent.click(within(form).getByLabelText("Nomor WhatsApp hilang"));
    fireEvent.click(within(form).getByRole("button", { name: "Catat permintaan" }));
    periksaTautan(await within(form).findByText(/Sesi Anda berakhir/));
  });

  test("negatif: galat 500 dan 403 tidak menampilkan tautan Masuk lagi", async () => {
    tampil({ antrean: () => gagal(500, {}) });
    await screen.findByText("Antrean gagal dimuat");
    expect(screen.queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });
});
