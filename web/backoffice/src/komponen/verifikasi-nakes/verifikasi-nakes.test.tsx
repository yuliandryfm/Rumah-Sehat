import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  KODE,
  buatKlienVerifikasiNakes,
  galatNakes,
  type AlasanNakes,
  type DetailNakes,
  type Gagal,
  type Hasil,
  type ItemAntreanNakes,
  type KlienVerifikasiNakes,
} from "../../lib/verifikasi-nakes/klien.ts";
import { validasiAfiliasi } from "../../lib/verifikasi-nakes/model.ts";
import { DaftarVerifikasiNakes } from "./DaftarVerifikasiNakes.tsx";
import { DetailVerifikasiNakes } from "./DetailVerifikasiNakes.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/verifikasi-nakes", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const NAKES = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f3c01";
const KLINIK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f3c02";
const STR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f3c03";
const SIP = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f3c04";
const LAMPAU = "2026-12-10T03:00:00Z";
const VERSI = "a".repeat(64);

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });
const gagal = (status: number, kode: string | null, isian: Gagal["isian"] = []): Promise<Gagal> =>
  Promise.resolve({ ...galatNakes(status, kode === null ? null : amplopGalat(kode)), isian });

const klinik = { partner_id: KLINIK, display_name: "Klinik Sehat Sentosa", city_name: "Jakarta Selatan", active: true };

const item = (o: Partial<ItemAntreanNakes> = {}): ItemAntreanNakes => ({
  health_worker_id: NAKES,
  full_name: "dr. Nakes Sintetis",
  profession: "doctor",
  clinic: klinik,
  verification_status: "pending",
  registered_at: LAMPAU,
  documents_complete: true,
  affiliation_recorded: false,
  sip_expires_on: "2030-12-31",
  ...o,
});

const detail = (o: Partial<DetailNakes> = {}): DetailNakes => ({
  health_worker_id: NAKES,
  full_name: "dr. Nakes Sintetis",
  profession: "doctor",
  verification_status: "pending",
  registered_at: LAMPAU,
  approved_at: null,
  clinic: klinik,
  licenses: [
    {
      license_id: STR,
      document_type_code: "str",
      document_number: "STR-SINTETIS-1",
      expires_on: null,
      expired: false,
      has_file: true,
      review_status: "pending",
      added_at: LAMPAU,
    },
    {
      license_id: SIP,
      document_type_code: "sip",
      document_number: "SIP-SINTETIS-1",
      expires_on: "2030-12-31",
      expired: false,
      has_file: false,
      review_status: "pending",
      added_at: LAMPAU,
    },
  ],
  affiliation: null,
  last_decision: null,
  checks: { documents_complete: false, licenses_valid: true, affiliation_recorded: false },
  can_decide: true,
  documents_version: VERSI,
  ...o,
});

const ALASAN: readonly AlasanNakes[] = [
  { code: "str_document_invalid", label: "Dokumen STR tidak terbaca" },
  { code: "affiliation_not_confirmed", label: "Klinik penaung tidak mengonfirmasi afiliasi Anda" },
];

function klienUji(o: Partial<KlienVerifikasiNakes> = {}): KlienVerifikasiNakes {
  return {
    antrean: () => ok({ items: [item()], nextCursor: null }),
    detail: () => ok(detail()),
    alasan: () => ok(ALASAN),
    bukaDokumen: () => ok({ url: "https://berkas.invalid/x" }),
    catatAfiliasi: () => ok({}),
    setujui: () => ok({}),
    tolak: () => ok({}),
    ...o,
  };
}

describe("antrean verifikasi tenaga kesehatan (US-203 AC1)", () => {
  test("menampilkan nakes, klinik, dan syarat bertulisan; tanpa pelanggaran a11y", async () => {
    const { container } = render(<DaftarVerifikasiNakes csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("dr. Nakes Sintetis")).toBeTruthy();
    expect(screen.getByText(/Dokter · Klinik Sehat Sentosa/)).toBeTruthy();
    expect(screen.getByText("Berkas STR dan SIP")).toBeTruthy();
    expect(screen.getByText(": belum")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Buka pengajuan dr. Nakes Sintetis" }).getAttribute("href")).toBe(`/verifikasi-nakes/${NAKES}`);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("filter status dan profesi dikirim ke API; cursor memuat halaman berikutnya", async () => {
    const antrean = vi.fn<KlienVerifikasiNakes["antrean"]>((f) =>
      ok(f.cursor === null ? { items: [item()], nextCursor: "c1" } : { items: [item({ health_worker_id: "x", full_name: "Psikolog Sintetis" })], nextCursor: null }),
    );
    render(<DaftarVerifikasiNakes csrfToken="csrf" klien={klienUji({ antrean })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat berikutnya" }));
    expect(await screen.findByText("Psikolog Sintetis")).toBeTruthy();
    expect(antrean).toHaveBeenLastCalledWith({ status: "pending", profesi: null, cursor: "c1" });
    fireEvent.change(screen.getByLabelText("Profesi"), { target: { value: "psychologist" } });
    await waitFor(() => {
      expect(antrean).toHaveBeenLastCalledWith({ status: "pending", profesi: "psychologist", cursor: null });
    });
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "rejected" } });
    await waitFor(() => {
      expect(antrean).toHaveBeenLastCalledWith({ status: "rejected", profesi: "psychologist", cursor: null });
    });
  });

  test("antrean kosong dan galat 403", async () => {
    render(<DaftarVerifikasiNakes csrfToken="csrf" klien={klienUji({ antrean: () => ok({ items: [], nextCursor: null }) })} />);
    expect(await screen.findByText("Belum ada tenaga kesehatan yang menunggu verifikasi.")).toBeTruthy();
    cleanup();
    render(<DaftarVerifikasiNakes csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403, "2003") })} />);
    expect(await screen.findByText("Menu ini hanya untuk Verifikator.")).toBeTruthy();
  });
});

describe("detail pengajuan tenaga kesehatan (US-203 AC1-AC3)", () => {
  test("tombol Buka hanya untuk dokumen berberkas; tanpa pelanggaran a11y", async () => {
    const bukaDokumen = vi.fn<KlienVerifikasiNakes["bukaDokumen"]>(() => ok({ url: "https://berkas.invalid/x" }));
    const buka = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ bukaDokumen })} />);
    expect(await screen.findByText("No. STR-SINTETIS-1")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Buka berkas SIP" })).toBeNull();
    expect(screen.getByText("Berkas belum diunggah tenaga kesehatan.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Buka berkas STR" }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith("https://berkas.invalid/x", "_blank", "noopener,noreferrer");
    });
    expect(bukaDokumen).toHaveBeenCalledWith(STR);
    expect(await pelanggaranA11y(container)).toEqual([]);
    buka.mockRestore();
  });

  test("Setujui nonaktif sampai syarat terpenuhi; afiliasi wajib diisi di layar", async () => {
    const catatAfiliasi = vi.fn<KlienVerifikasiNakes["catatAfiliasi"]>(() => ok({}));
    render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ catatAfiliasi })} />);
    const setujui = await screen.findByRole("button", { name: "Setujui tenaga kesehatan" });
    expect((setujui as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Simpan konfirmasi" }));
    expect(await screen.findByText("Isi tanggal konfirmasi.")).toBeTruthy();
    expect(screen.getByText("Isi cara konfirmasi.")).toBeTruthy();
    expect(screen.getByText("Isi nama petugas klinik.")).toBeTruthy();
    expect(catatAfiliasi).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Tanggal konfirmasi"), { target: { value: "2026-12-01" } });
    fireEvent.change(screen.getByLabelText("Cara konfirmasi"), { target: { value: " Telepon ke klinik " } });
    fireEvent.change(screen.getByLabelText("Nama petugas klinik"), { target: { value: "Petugas Sintetis" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan konfirmasi" }));
    await waitFor(() => {
      expect(catatAfiliasi).toHaveBeenCalledWith(NAKES, {
        confirmed_on: "2026-12-01",
        confirmation_method: " Telepon ke klinik ",
        clinic_officer_name: "Petugas Sintetis",
      });
    });
    expect(await screen.findByText("Konfirmasi afiliasi tersimpan")).toBeTruthy();
  });

  test("setujui mengirim documents_version; 3170 dari server tampil di dialog", async () => {
    const siap = detail({
      checks: { documents_complete: true, licenses_valid: true, affiliation_recorded: true },
      affiliation: { confirmed_on: "2026-12-01", confirmation_method: "Telepon", clinic_officer_name: "Petugas", recorded_at: LAMPAU, current: true },
    });
    const setujui = vi.fn<KlienVerifikasiNakes["setujui"]>(() => gagal(409, KODE.afiliasiBelum));
    render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ detail: () => ok(siap), setujui })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Setujui tenaga kesehatan" }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Setujui tenaga kesehatan" }));
    expect(await within(dialog).findByText("Catat konfirmasi afiliasi dari klinik sebelum menyetujui.")).toBeTruthy();
    expect(setujui).toHaveBeenCalledWith(NAKES, VERSI);
  });

  test("tolak wajib memilih alasan dari daftar; 3173 menutup dialog dan memuat ulang", async () => {
    const tolak = vi.fn<KlienVerifikasiNakes["tolak"]>(() => gagal(409, KODE.sudahDiputuskan));
    const muat = vi.fn<KlienVerifikasiNakes["detail"]>(() => ok(detail()));
    render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ tolak, detail: muat })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tolak pengajuan" }));
    const dialog = await screen.findByRole("alertdialog");
    const pilih = within(dialog).getByLabelText("Alasan penolakan");
    expect(within(pilih).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Pilih alasan",
      "Dokumen STR tidak terbaca",
      "Klinik penaung tidak mengonfirmasi afiliasi Anda",
    ]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pengajuan" }));
    expect(await within(dialog).findByText("Pilih alasan penolakan.")).toBeTruthy();
    expect(tolak).not.toHaveBeenCalled();
    fireEvent.change(pilih, { target: { value: "str_document_invalid" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pengajuan" }));
    expect(await screen.findByText("Pengajuan ini sudah diputuskan. Muat ulang halaman untuk melihat keputusan terbaru.")).toBeTruthy();
    expect(tolak).toHaveBeenCalledWith(NAKES, "str_document_invalid", VERSI);
    expect(muat.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  test("pengajuan ditolak menampilkan label alasan dan tanpa tombol keputusan", async () => {
    const d = detail({
      verification_status: "rejected",
      can_decide: false,
      last_decision: { decision: "rejected", reason_code: "str_document_invalid", decided_at: LAMPAU },
    });
    render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ detail: () => ok(d) })} />);
    expect(await screen.findByText(/Alasan: Dokumen STR tidak terbaca/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui tenaga kesehatan" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Simpan konfirmasi" })).toBeNull();
  });

  test("konfirmasi lama dari putaran ditolak ditandai tidak berlaku", async () => {
    const d = detail({
      affiliation: { confirmed_on: "2026-11-01", confirmation_method: "Telepon", clinic_officer_name: "Petugas Lama", recorded_at: LAMPAU, current: false },
    });
    render(<DetailVerifikasiNakes csrfToken="csrf" healthWorkerId={NAKES} klien={klienUji({ detail: () => ok(d) })} />);
    expect(await screen.findByText("Catatan berikut dari pengajuan sebelumnya dan tidak berlaku untuk pengajuan ini.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Simpan konfirmasi" })).toBeTruthy();
  });
});

describe("model dan klien", () => {
  test("validasi afiliasi: tanggal setelah hari ini ditolak", () => {
    expect(validasiAfiliasi({ confirmed_on: "2026-12-15", confirmation_method: "a", clinic_officer_name: "b" }, "2026-12-14")).toEqual({
      confirmed_on: "Tanggal konfirmasi tidak boleh setelah hari ini.",
    });
    expect(validasiAfiliasi({ confirmed_on: "2026-12-14", confirmation_method: "a", clinic_officer_name: "b" }, "2026-12-14")).toEqual({});
  });

  test("klien mengirim X-CSRF-Token, badan afiliasi dirapikan, dan galat kode dipetakan", async () => {
    const dipanggil: { url: string; method: string; csrf: string | null; body: string }[] = [];
    const klien = buatKlienVerifikasiNakes("csrf-1", {
      basis: "http://bff.invalid/api/bff",
      fetch: async (r) => {
        const req = r as Request;
        dipanggil.push({ url: req.url, method: req.method, csrf: req.headers.get("x-csrf-token"), body: await req.clone().text() });
        return new Response(JSON.stringify(amplopGalat(KODE.izinBerakhir)), { status: 409, headers: { "content-type": "application/json" } });
      },
    });
    const h = await klien.catatAfiliasi(NAKES, { confirmed_on: "2026-12-01", confirmation_method: " Telepon ", clinic_officer_name: " Petugas " });
    expect(h.ok).toBe(false);
    expect(dipanggil[0]?.csrf).toBe("csrf-1");
    expect(JSON.parse(dipanggil[0]?.body ?? "")).toEqual({ confirmed_on: "2026-12-01", confirmation_method: "Telepon", clinic_officer_name: "Petugas" });
    const s = await klien.setujui(NAKES, VERSI);
    expect(s.ok ? null : s.pesan).toBe("STR atau SIP sudah berakhir. Pengajuan tidak dapat disetujui.");
    expect(dipanggil[1]?.url).toBe(`http://bff.invalid/api/bff/backoffice/v1/health-worker-verifications/${NAKES}/approve`);
  });
});
