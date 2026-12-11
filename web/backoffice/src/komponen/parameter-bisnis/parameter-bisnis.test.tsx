import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienParameterBisnis,
  galatParameter,
  type Gagal,
  type Hasil,
  type KlienParameterBisnis,
  type ParameterBisnis as DataParameter,
} from "../../lib/parameter-bisnis/klien.ts";
import { INFO_PARAMETER, KELOMPOK, formatNilai, namaParameter, uraiNilai } from "../../lib/parameter-bisnis/model.ts";
import { ParameterBisnis } from "./ParameterBisnis.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/parameter-bisnis", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const LAMPAU = "2026-12-01T03:00:00Z";
const MENDATANG = "2099-01-01T01:00:00Z";
const ID_TERJADWAL = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c02";

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });
const gagal = (status: number, kode: string | null, isian: Gagal["isian"] = []): Promise<Gagal> =>
  Promise.resolve({ ok: false, status, kode, pesan: galatParameter(status, kode === null ? null : amplopGalat(kode)).pesan, isian });

/** Angka sintetis untuk tampilan, bukan nilai bisnis. */
const param = (o: Partial<DataParameter> = {}): DataParameter => ({
  param_code: "pb_02",
  scope_key: "",
  unit: "minute",
  current: { business_parameter_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c01", value: 15, effective_from: LAMPAU },
  scheduled: [],
  history: [],
  ...o,
});

function klien(o: Partial<KlienParameterBisnis> = {}): KlienParameterBisnis {
  return { daftar: () => ok([]), simpan: () => gagal(500, null), batalkan: () => gagal(500, null), ...o };
}

describe("model parameter bisnis (US-812)", () => {
  test("setiap parameter PB-01-PB-10 dan PB-15-PB-20 punya label dan tepat satu kelompok", () => {
    const kode = Object.keys(INFO_PARAMETER).sort();
    expect(kode).toEqual(["pb_01", "pb_02", "pb_03", "pb_04", "pb_05", "pb_06", "pb_07", "pb_08", "pb_09", "pb_10", "pb_15", "pb_16", "pb_17", "pb_18", "pb_19", "pb_20"]);
    expect(KELOMPOK.flatMap((k) => k.kode).sort()).toEqual(kode);
  });

  test("nilai: bilangan bulat lebih dari nol, pemisah ribuan titik; kosong, nol, negatif, pecahan ditolak (AC3)", () => {
    expect(uraiNilai("15")).toBe(15);
    expect(uraiNilai(" 1.440 ")).toBe(1_440);
    for (const salah of ["", "0", "-5", "1,5", "2.5e3", "abc", "2147483648"]) expect(uraiNilai(salah)).toBeUndefined();
    expect(formatNilai(1_440, "minute")).toBe("1.440 menit");
    expect(formatNilai(3, "workday")).toBe("3 hari kerja");
    expect(namaParameter("pb_01", "home_visit")).toBe("Batas pembatalan berbayar-kembali: Home visit");
    expect(namaParameter("pb_09", "")).toBe("Peringatan sebelum SIP berakhir");
  });

  test("klien memanggil BFF dengan CSRF, isi permintaan sesuai API, dan memetakan 3005 ke pesan terkendali", async () => {
    const badan: unknown[] = [];
    const f = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      expect(r.headers.get("x-csrf-token")).toBe("t");
      const jalur = new URL(r.url).pathname;
      if (r.method === "POST") badan.push([jalur, await r.json()]);
      if (jalur.endsWith("/cancel")) return Response.json(amplopGalat(RC.konflikStatus), { status: 409 });
      if (r.method === "POST") return Response.json(amplop({ business_parameter_id: "x", effective_from: LAMPAU }), { status: 201 });
      return Response.json(amplop({ items: [] }), { status: 200 });
    });
    const k = buatKlienParameterBisnis("t", { basis: "http://bff.test/bff", fetch: f });
    expect(await k.daftar()).toEqual({ ok: true, data: [] });
    expect((await k.simpan("pb_01", "home_visit", 12, null)).ok).toBe(true);
    expect((await k.simpan("pb_02", "", 20, "2099-01-01T08:00:00+07:00")).ok).toBe(true);
    const h = await k.batalkan(ID_TERJADWAL, "salah jadwal");
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.pesan).toMatch(/sudah berlaku/);
    expect(badan).toEqual([
      ["/bff/backoffice/v1/business-parameters", { param_code: "pb_01", scope_key: "home_visit", value: 12 }],
      ["/bff/backoffice/v1/business-parameters", { param_code: "pb_02", scope_key: "", value: 20, effective_from: "2099-01-01T08:00:00+07:00" }],
      [`/bff/backoffice/v1/business-parameters/${ID_TERJADWAL}/cancel`, { reason: "salah jadwal" }],
    ]);
  });
});

describe("ParameterBisnis (US-812)", () => {
  test("tabel per kelompok: nilai berlaku dengan satuan, perubahan terjadwal, dan peringatan tanpa nilai berlaku; tanpa pelanggaran a11y", async () => {
    const data = [
      param({ param_code: "pb_01", scope_key: "home_visit", unit: "hour", current: { business_parameter_id: "a", value: 24, effective_from: LAMPAU } }),
      param({ scheduled: [{ business_parameter_id: ID_TERJADWAL, value: 20, effective_from: MENDATANG }] }),
      param({ param_code: "pb_09", unit: "day", current: null }),
    ];
    const { container } = render(<ParameterBisnis csrfToken="c" klien={klien({ daftar: () => ok(data) })} />);
    const pembatalan = await screen.findByRole("table", { name: "Pembatalan dan pembayaran" });
    expect(within(pembatalan).getByRole("row", { name: /Home visit/ }).textContent).toContain("24 jam sebelum jadwal");
    const jadwal = screen.getByRole("table", { name: "Sesi, jadwal, dan antrean" });
    const pb02 = within(jadwal).getByRole("row", { name: /Toleransi keterlambatan pasien/ });
    expect(pb02.textContent).toContain("15 menit");
    expect(pb02.textContent).toContain("20 menit mulai");
    expect(within(pb02).getByRole("button", { name: /Batalkan perubahan Toleransi keterlambatan pasien/ })).toBeTruthy();
    expect(screen.getByText("Ada parameter tanpa nilai berlaku")).toBeTruthy();
    expect(screen.getByText("Belum ada nilai berlaku")).toBeTruthy();
    expect(screen.queryByRole("table", { name: "Pesanan produk dan pengiriman" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("ubah: nilai nol ditolak di peramban; nilai sah dikirim tanpa satuan, berlaku segera (AC1, AC3)", async () => {
    const simpan = vi.fn(() => ok({}));
    const daftar = vi.fn(() => ok([param()]));
    render(<ParameterBisnis csrfToken="c" klien={klien({ daftar, simpan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah Toleransi keterlambatan pasien bergabung ke sesi konsultasi" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/Berlaku sekarang: 15 menit/)).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText("Nilai baru (menit)"), { target: { value: "0" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan nilai" }));
    expect(await within(dialog).findByText("Isi angka bulat lebih dari nol dalam menit.")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Nilai baru (menit)"), { target: { value: "20" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan nilai" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith("pb_02", "", 20, null);
    });
    expect(await screen.findByText("Toleransi keterlambatan pasien bergabung ke sesi konsultasi sekarang 20 menit.")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(daftar).toHaveBeenCalledTimes(2);
  });

  test("ubah terjadwal: tanggal dikirim sebagai WIB; galat isian dan bentrok dari server tampil", async () => {
    const simpan = vi
      .fn<KlienParameterBisnis["simpan"]>()
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid, [{ field: "effective_from", message: "Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera" }]))
      .mockImplementationOnce(() => gagal(409, RC.konflikStatus));
    render(<ParameterBisnis csrfToken="c" klien={klien({ daftar: () => ok([param()]), simpan })} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Ubah Toleransi keterlambatan/ }));
    const dialog = screen.getByRole("dialog");
    fireEvent.change(within(dialog).getByLabelText("Nilai baru (menit)"), { target: { value: "25" } });
    fireEvent.change(within(dialog).getByLabelText("Berlaku mulai (opsional)"), { target: { value: "2099-01-01T08:00" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan nilai" }));
    expect(await within(dialog).findByText("Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera")).toBeTruthy();
    expect(simpan).toHaveBeenLastCalledWith("pb_02", "", 25, "2099-01-01T08:00:00+07:00");
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan nilai" }));
    expect(await within(dialog).findByText(/waktu berlaku yang sama/)).toBeTruthy();
  });

  test("batalkan perubahan terjadwal: alasan wajib, lalu dikirim; galat ditampilkan tanpa isi mentah", async () => {
    const batalkan = vi.fn<KlienParameterBisnis["batalkan"]>().mockImplementationOnce(() => ok({})).mockImplementationOnce(() => gagal(409, RC.konflikStatus));
    const data = [param({ scheduled: [{ business_parameter_id: ID_TERJADWAL, value: 20, effective_from: MENDATANG }] })];
    render(<ParameterBisnis csrfToken="c" klien={klien({ daftar: () => ok(data), batalkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Batalkan perubahan Toleransi keterlambatan pasien/ }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan perubahan" }));
    expect(await within(dialog).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(batalkan).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "jadwal salah" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan perubahan" }));
    await waitFor(() => {
      expect(batalkan).toHaveBeenCalledWith(ID_TERJADWAL, "jadwal salah");
    });
    expect(await screen.findByText(/dibatalkan\.$/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Batalkan perubahan Toleransi keterlambatan pasien/ }));
    fireEvent.change(screen.getByLabelText("Alasan (wajib)"), { target: { value: "lagi" } });
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Batalkan perubahan" }));
    expect(await screen.findByText("Perubahan belum dibatalkan")).toBeTruthy();
  });

  test("bukan Super Admin: pesan hak akses dari kode status", async () => {
    render(<ParameterBisnis csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Super Admin.")).toBeTruthy();
  });
});
