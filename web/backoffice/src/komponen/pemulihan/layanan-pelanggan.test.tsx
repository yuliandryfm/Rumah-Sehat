// trace: ADR-032 7.3 (peran Layanan Pelanggan, J1, J2, J3, pemisahan tugas); US-1904 AC9; rancangan A32-T15 §3.4, K-14, K-18; W8
import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import type { KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { PenyediaAntrean, type KlienBeranda } from "../PenyediaAntrean.tsx";
import { AntreanPemulihan } from "./AntreanPemulihan.tsx";
import { ID, NOMOR_KANTOR, PEER_OK, PEER_TOLAK, SEKARANG, detail, gagal, isianTerlarang, klienUji, ok, pelanggaranA11y } from "./testing/data.ts";

const LP = ["Layanan Pelanggan"] as const;
/** Sesudah `j3_available_at` contoh (3 Mar 2027 10.00 WIB). */
const SESUDAH_J3 = Date.parse("2027-03-03T03:00:00Z");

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

const menunggu = (o: Parameters<typeof detail>[0] = {}) =>
  detail({
    status: "awaiting_verification",
    office_phone: NOMOR_KANTOR,
    peer_responses: [
      { peer_response_id: PEER_OK, response: "confirm", created_at: "2027-03-01T03:40:00Z" },
      { peer_response_id: PEER_TOLAK, response: "reject", created_at: "2027-03-01T03:41:00Z" },
    ],
    ...o,
  });

async function buka(o: Parameters<typeof klienUji>[0] = {}, subPeran: readonly string[] = LP, jam = SEKARANG) {
  const k = klienUji(o);
  const hasil = render(<AntreanPemulihan csrfToken="csrf" subPeran={subPeran} klien={k} jam={() => jam} />);
  fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
  const panel = await screen.findByRole("region", { name: "Detail permintaan" });
  await within(panel).findByText(/Membuka detail ini tercatat/);
  return { panel, container: hasil.container };
}

async function bukaFormVerifikasi(o: Parameters<typeof klienUji>[0] = {}, jam = SEKARANG) {
  const { panel, container } = await buka({ detail: () => ok(menunggu()), ...o }, LP, jam);
  fireEvent.click(within(panel).getByRole("button", { name: "Catat verifikasi" }));
  const form = await within(panel).findByRole("region", { name: "Catat verifikasi" });
  return { panel, form, container };
}

describe("aksi Layanan Pelanggan (P8b)", () => {
  test("Ambil (status Baru): tanpa memuat ulang detail otomatis; panel ditutup dan antrean dimuat ulang", async () => {
    const ambil = vi.fn(() => ok(null));
    const detailFn = vi.fn(() => ok(detail()));
    const antrean = vi.fn(() => klienUji().antrean({}));
    const { panel } = await buka({ ambil, detail: detailFn, antrean });
    expect(antrean).toHaveBeenCalledTimes(1);
    fireEvent.click(within(panel).getByRole("button", { name: "Ambil" }));
    expect(await screen.findByText("Permintaan menunggu verifikasi.")).toBeTruthy();
    expect(ambil).toHaveBeenCalledWith(ID);
    expect(detailFn).toHaveBeenCalledTimes(1);
    expect(antrean).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("region", { name: "Detail permintaan" })).toBeNull();
  });

  test("TD-596: aksi berhasil memuat ulang hitungan Beranda dan angka tab; negatif: aksi gagal tidak memuat ulang", async () => {
    const ringkasanAntrean = vi.fn(() => Promise.resolve({ ok: true as const, data: { as_of: "2027-03-01T03:00:00Z", queues: [] } }));
    const kosong = () => Promise.resolve({ ok: true as const, data: { items: [], hasMore: false } });
    const beranda = { identitas: kosong, perusahaan: kosong, pemulihan: kosong, ringkasanAntrean } as unknown as KlienBeranda;
    const tampilDengan = (ambil: KlienPemulihan["ambil"]) =>
      render(
        <PenyediaAntrean csrfToken="csrf" subPeran={LP} klien={beranda}>
          <AntreanPemulihan csrfToken="csrf" subPeran={LP} klien={klienUji({ ambil, detail: () => ok(detail()) })} jam={() => SEKARANG} />
        </PenyediaAntrean>,
      );
    tampilDengan(() => gagal(409, amplopGalat(RC.konflikStatus, undefined, "Status berubah")));
    fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
    let panel = await screen.findByRole("region", { name: "Detail permintaan" });
    await waitFor(() => {
      expect(ringkasanAntrean).toHaveBeenCalledTimes(1); // pemuatan awal kerangka
    });
    fireEvent.click(await within(panel).findByRole("button", { name: "Ambil" }));
    expect(await within(panel).findByText("Tindakan gagal")).toBeTruthy();
    expect(ringkasanAntrean).toHaveBeenCalledTimes(1);
    cleanup();
    ringkasanAntrean.mockClear();
    tampilDengan(() => ok(null));
    fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
    panel = await screen.findByRole("region", { name: "Detail permintaan" });
    fireEvent.click(await within(panel).findByRole("button", { name: "Ambil" }));
    expect(await screen.findByText("Permintaan menunggu verifikasi.")).toBeTruthy();
    await waitFor(() => {
      expect(ringkasanAntrean).toHaveBeenCalledTimes(2);
    });
  });

  test("Verifikator saja tidak ditawari Ambil atau Catat verifikasi", async () => {
    const { panel } = await buka({}, ["Verifikator"]);
    expect(within(panel).queryByRole("button", { name: "Ambil" })).toBeNull();
    cleanup();
    const p2 = (await buka({ detail: () => ok(menunggu()) }, ["Verifikator"])).panel;
    expect(within(p2).queryByRole("button", { name: "Catat verifikasi" })).toBeNull();
  });

  test("negatif pemisahan tugas: recorded_by_me → Catat verifikasi nonaktif dengan alasan tertulis", async () => {
    const { panel } = await buka({ detail: () => ok(menunggu({ recorded_by_me: true })) });
    const tombol = within(panel).getByRole<HTMLButtonElement>("button", { name: "Catat verifikasi" });
    expect(tombol.disabled).toBe(true);
    const alasan = document.getElementById(tombol.getAttribute("aria-describedby") ?? "");
    expect(alasan?.textContent).toBe("Permintaan ini tidak dapat Anda proses (pemisahan tugas)");
  });

  test("negatif W8: formulir verifikasi tanpa isian kode/OTP/password/kode pemulihan; pengingat larangan dan petunjuk catatan", async () => {
    const { form } = await bukaFormVerifikasi({}, SESUDAH_J3);
    fireEvent.click(within(form).getByLabelText("J3 Telepon balik ke nomor kantor"));
    expect(isianTerlarang(form)).toEqual([]);
    expect(form.querySelector("input[type=password]")).toBeNull();
    expect(within(form).getByText("Petugas dilarang meminta atau menerima kode OTP, password, atau kode pemulihan.")).toBeTruthy();
    expect(within(form).getByText("Maks. 500 karakter. Jangan tulis kode, password, atau kode pemulihan.")).toBeTruthy();
    expect(within(form).getByText("Telepon nomor ini dari berkas perusahaan, bukan nomor yang diberikan penelepon.")).toBeTruthy();
    expect(within(form).getByText(NOMOR_KANTOR)).toBeTruthy();
  });

  test("negatif: J3 nonaktif sebelum j3_available_at (HR aktif lain > 0) dengan alasan; aktif sesudahnya", async () => {
    const { form } = await bukaFormVerifikasi();
    const j3 = within(form).getByLabelText<HTMLInputElement>("J3 Telepon balik ke nomor kantor");
    expect(j3.disabled).toBe(true);
    expect(document.getElementById(j3.getAttribute("aria-describedby") ?? "")?.textContent).toBe("J3 dapat dicatat mulai 3 Mar 2027, 10.00 WIB");
    cleanup();
    const sesudah = await bukaFormVerifikasi({}, SESUDAH_J3);
    expect((within(sesudah.form).getByLabelText<HTMLInputElement>("J3 Telepon balik ke nomor kantor")).disabled).toBe(false);
  });

  test("negatif: nomor kantor baru diubah → peringatan 3118 dan J3 nonaktif; bukan pendaftar → J3 nonaktif 3119", async () => {
    const { panel, form } = await bukaFormVerifikasi({ detail: () => ok(menunggu({ office_phone_recently_changed: true })) }, SESUDAH_J3);
    expect(within(panel).getAllByText("Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator").length).toBeGreaterThan(0);
    expect((within(form).getByLabelText<HTMLInputElement>("J3 Telepon balik ke nomor kantor")).disabled).toBe(true);
    cleanup();
    const b = await bukaFormVerifikasi({ detail: () => ok(menunggu({ requester_is_registrant: false })) }, SESUDAH_J3);
    const j3 = within(b.form).getByLabelText<HTMLInputElement>("J3 Telepon balik ke nomor kantor");
    expect(j3.disabled).toBe(true);
    expect(document.getElementById(j3.getAttribute("aria-describedby") ?? "")?.textContent).toBe("Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan");
  });

  test("J1 tanpa jawaban Konfirmasi → J1 nonaktif dengan alasan; hanya jawaban Konfirmasi yang dapat dipilih", async () => {
    const { form } = await bukaFormVerifikasi({
      detail: () => ok(menunggu({ peer_responses: [{ peer_response_id: PEER_TOLAK, response: "reject", created_at: "2027-03-01T03:41:00Z" }] })),
    });
    const j1 = within(form).getByLabelText<HTMLInputElement>("J1 Konfirmasi HR rekan");
    expect(j1.disabled).toBe(true);
    expect(document.getElementById(j1.getAttribute("aria-describedby") ?? "")?.textContent).toBe("Konfirmasi rekan HR masih ditunggu");
    cleanup();
    const b = await bukaFormVerifikasi();
    fireEvent.click(within(b.form).getByLabelText("J1 Konfirmasi HR rekan"));
    const jawaban = within(b.form).getByRole("group", { name: "Jawaban rekan" });
    expect(within(jawaban).getAllByRole("radio")).toHaveLength(1);
    expect(within(jawaban).getByLabelText(new RegExp(PEER_OK))).toBeTruthy();
  });

  test("badan J1 tanpa isian J3 (cocok dengan CHECK backend)", async () => {
    const verifikasi = vi.fn(() => ok(null));
    const { form } = await bukaFormVerifikasi({ verifikasi });
    fireEvent.click(within(form).getByLabelText("J1 Konfirmasi HR rekan"));
    fireEvent.click(within(form).getByLabelText(new RegExp(PEER_OK)));
    fireEvent.click(within(form).getByLabelText("Berhasil"));
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    await waitFor(() => { expect(verifikasi).toHaveBeenCalledTimes(1); });
    expect(verifikasi).toHaveBeenCalledWith(ID, { route: "j1", outcome: "confirmed", peer_response_id: PEER_OK, note: null });
    expect(await screen.findByText("Verifikasi tercatat.")).toBeTruthy();
  });

  test("badan J3 tanpa peer_response_id; J3 Berhasil wajib dua kotak dan nama penerima", async () => {
    const verifikasi = vi.fn(() => ok(null));
    const { form } = await bukaFormVerifikasi({ verifikasi }, SESUDAH_J3);
    fireEvent.click(within(form).getByLabelText("J3 Telepon balik ke nomor kantor"));
    fireEvent.click(within(form).getByLabelText("Berhasil"));
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    expect(await within(form).findByText("Nama penerima telepon wajib diisi untuk hasil Berhasil lewat J3.")).toBeTruthy();
    expect(verifikasi).not.toHaveBeenCalled();
    const kotak1 = within(form).getByLabelText<HTMLInputElement>("Nomor kantor dari berkas perusahaan sudah ditelepon");
    const kotak2 = within(form).getByLabelText<HTMLInputElement>(/^Penerima telepon membenarkan permintaan/);
    expect(kotak1.checked).toBe(false);
    expect(kotak2.checked).toBe(false);
    fireEvent.click(kotak1);
    fireEvent.click(kotak2);
    fireEvent.change(within(form).getByLabelText("Nama penerima telepon"), { target: { value: " Sari A. " } });
    fireEvent.change(within(form).getByLabelText("Catatan (opsional)"), { target: { value: "Ditelepon pukul 10" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    await waitFor(() => { expect(verifikasi).toHaveBeenCalledTimes(1); });
    expect(verifikasi).toHaveBeenCalledWith(ID, {
      route: "j3",
      outcome: "confirmed",
      office_phone_called: true,
      requester_confirmed_in_person: true,
      contact_name: "Sari A.",
      note: "Ditelepon pukul 10",
    });
  });

  test("catatan lebih dari 500 karakter ditolak di klien", async () => {
    const verifikasi = vi.fn(() => ok(null));
    const { form } = await bukaFormVerifikasi({ verifikasi });
    fireEvent.click(within(form).getByLabelText("J1 Konfirmasi HR rekan"));
    fireEvent.click(within(form).getByLabelText(new RegExp(PEER_OK)));
    fireEvent.click(within(form).getByLabelText("Berhasil"));
    fireEvent.change(within(form).getByLabelText("Catatan (opsional)"), { target: { value: "a".repeat(501) } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    expect(await within(form).findByText("Catatan paling banyak 500 karakter.")).toBeTruthy();
    expect(verifikasi).not.toHaveBeenCalled();
  });

  test.each([
    [RC.konflikStatus, "Konflik status", "Status permintaan sudah berubah. Muat ulang detail."],
    [RC.pemulihanPemisahanTugas, "Permintaan ini tidak dapat Anda proses (pemisahan tugas)", "Permintaan ini tidak dapat Anda proses (pemisahan tugas)"],
    [RC.pemulihanNomorKantorBaruDiubah, "Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator", "Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator"],
    [RC.pemulihanBukanPendaftar, "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan", "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan"],
    [RC.pemulihanKonfirmasiRekanDitunggu, "Konfirmasi rekan HR masih ditunggu", "Konfirmasi rekan HR masih ditunggu"],
  ])("409 %s → pesan dari kode", async (kode, pesanServer, pesan) => {
    const { panel, form } = await bukaFormVerifikasi({ verifikasi: () => gagal(409, amplopGalat(kode, undefined, pesanServer)) });
    fireEvent.click(within(form).getByLabelText("J1 Konfirmasi HR rekan"));
    fireEvent.click(within(form).getByLabelText(new RegExp(PEER_OK)));
    fireEvent.click(within(form).getByLabelText("Berhasil"));
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    const alert = await within(panel).findByRole("alert");
    expect(alert.textContent).toContain(pesan);
  });

  test("3005 → tombol Muat ulang detail mengambil detail lagi hanya atas klik staf", async () => {
    const d2 = vi.fn(() => ok(detail()));
    const p2 = (await buka({ detail: d2, ambil: () => gagal(409, amplopGalat(RC.konflikStatus, undefined, "Konflik status")) })).panel;
    fireEvent.click(within(p2).getByRole("button", { name: "Ambil" }));
    await within(p2).findByText("Status permintaan sudah berubah. Muat ulang detail.");
    expect(d2).toHaveBeenCalledTimes(1);
    fireEvent.click(within(p2).getByRole("button", { name: "Muat ulang detail" }));
    await waitFor(() => { expect(d2).toHaveBeenCalledTimes(2); });
  });

  test("Batalkan: panel konfirmasi sebaris; Batal mengembalikan fokus tanpa panggilan; Ya, batalkan memanggil API", async () => {
    const batalkan = vi.fn(() => ok(null));
    const { panel } = await buka({ batalkan, detail: () => ok(menunggu()) });
    const pemicu = within(panel).getByRole("button", { name: "Batalkan" });
    fireEvent.click(pemicu);
    const konfirmasi = within(panel).getByRole("group", { name: "Batalkan permintaan ini?" });
    expect(document.activeElement?.textContent).toBe("Batalkan permintaan ini?");
    fireEvent.click(within(konfirmasi).getByRole("button", { name: "Batal" }));
    expect(batalkan).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(within(panel).getByRole("button", { name: "Batalkan" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Batalkan" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, batalkan" }));
    expect(await screen.findByText("Dibatalkan.")).toBeTruthy();
    expect(batalkan).toHaveBeenCalledWith(ID);
  });

  test("status final: tanpa aksi Layanan Pelanggan", async () => {
    const { panel } = await buka({ detail: () => ok(detail({ status: "cancelled" })) });
    for (const n of ["Ambil", "Catat verifikasi", "Batalkan"]) expect(within(panel).queryByRole("button", { name: n })).toBeNull();
  });

  test("axe: formulir verifikasi J3 dan panel konfirmasi tanpa pelanggaran", async () => {
    const { form, container } = await bukaFormVerifikasi({}, SESUDAH_J3);
    fireEvent.click(within(form).getByLabelText("J3 Telepon balik ke nomor kantor"));
    fireEvent.click(within(form).getByRole("button", { name: "Simpan verifikasi" }));
    await within(form).findByText("Pilih hasil verifikasi.");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
