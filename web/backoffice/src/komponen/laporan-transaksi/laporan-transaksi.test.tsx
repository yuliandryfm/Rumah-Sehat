import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  PESAN_EKSPOR_DIBATASI,
  buatKlienLaporan,
  galatLaporan,
  type HasilEkspor,
  type KlienLaporan,
  type RingkasanTransaksi,
  type Transaksi,
} from "../../lib/laporan-transaksi/klien.ts";
import {
  SARINGAN_KOSONG,
  paramSaringan,
  periksaSaringan,
  saringanAwal,
  tanggalWib,
  waktuBayar,
} from "../../lib/laporan-transaksi/model.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { LaporanTransaksi } from "./LaporanTransaksi.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/laporan-transaksi", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const transaksi = (o: Partial<Transaksi> = {}): Transaksi => ({
  paid_at: "2027-03-01T03:00:00Z",
  payment_method_code: "QRIS",
  gateway_provider: "doku_simulation",
  partner_price_idr: 100000,
  margin_idr: 10000,
  shipping_fee_idr: 0,
  transaction_fee_idr: 0,
  mdr_idr: 700,
  partner_share_idr: 99300,
  total_idr: 110000,
  order: {
    order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a30",
    order_number: "RS-270301-7K2M9Q",
    order_kind: "clinic_registration",
    status: "confirmed",
    partner_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40",
    partner_name: "Klinik Sehat Sentosa",
  },
  ...o,
});

const vaTransaksi = transaksi({
  payment_method_code: "VIRTUAL_ACCOUNT_BCA",
  gateway_provider: "doku",
  partner_price_idr: 200000,
  margin_idr: 20000,
  transaction_fee_idr: 4440,
  mdr_idr: null,
  partner_share_idr: 200000,
  total_idr: 224440,
  order: {
    order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31",
    order_number: "RS-270301-8M3N0R",
    order_kind: "lab_registration",
    status: "cancelled_by_patient",
    partner_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40",
    partner_name: "Lab Sehat Sentosa",
  },
});

const jumlah: RingkasanTransaksi = {
  transaction_count: 2,
  total_idr: 334440,
  partner_price_idr: 300000,
  margin_idr: 30000,
  shipping_fee_idr: 0,
  transaction_fee_idr: 4440,
  mdr_idr: 700,
  partner_share_idr: 299300,
};

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

/** Klien tiruan: setiap metode dapat diganti per test. */
function klienUji(o: Partial<KlienLaporan> = {}): KlienLaporan {
  return {
    daftar: () => ok({ item: [transaksi(), vaTransaksi], berikutnya: null }),
    ringkasan: () => ok(jumlah),
    ekspor: () => ok({ filename: "transaksi-pasien-20270301T030000Z.csv", csv: "﻿a,b\r\n", row_count: 2 } satisfies HasilEkspor),
    rekanan: () => ok([{ id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", nama: "Klinik Sehat Sentosa" }]),
    ...o,
  };
}

const SEKARANG = new Date("2027-03-15T05:00:00Z");

describe("model laporan transaksi", () => {
  test("periode dalam WIB: bulan berjalan sebagai saringan awal, tengah malam WIB tidak bergeser hari", () => {
    expect(tanggalWib(new Date("2027-03-15T16:59:59Z"))).toBe("2027-03-15");
    expect(tanggalWib(new Date("2027-03-15T17:00:00Z"))).toBe("2027-03-16");
    expect(saringanAwal(SEKARANG)).toEqual({ dari: "2027-03-01", sampai: "2027-03-15", rekanan: "", jenis: "", status: "" });
    expect(saringanAwal(new Date("2027-02-28T18:00:00Z")).dari).toBe("2027-03-01");
  });

  test("pemeriksaan periode: tanggal ada di kalender, akhir tidak sebelum awal, rentang paling panjang 366 hari", () => {
    const s = (dari: string, sampai: string) => periksaSaringan({ ...SARINGAN_KOSONG, dari, sampai });
    expect(s("2027-03-01", "2027-03-31")).toEqual({});
    expect(s("", "")).toEqual({});
    expect(s("2027-03-01", "")).toEqual({});
    expect(s("2027-03-02", "2027-03-01").sampai).toBe("Tanggal akhir tidak boleh sebelum tanggal awal.");
    expect(s("2027-02-30", "2027-03-01").dari).toBe("Isi tanggal awal yang valid.");
    expect(s("2027-03-01", "2027-13-01").sampai).toBe("Isi tanggal akhir yang valid.");
    expect(s("2027-3-1", "").dari).toBe("Isi tanggal awal yang valid.");
    expect(s("2026-01-01", "2027-01-01")).toEqual({});
    expect(s("2026-01-01", "2027-01-02").sampai).toBe("Rentang paling panjang 366 hari. Persempit periode.");
    expect(s("2028-02-29", "2028-02-29")).toEqual({});
  });

  test("parameter kueri hanya memuat isian yang terisi", () => {
    expect(paramSaringan(SARINGAN_KOSONG)).toEqual({});
    expect(paramSaringan({ dari: "2027-03-01", sampai: "", rekanan: "r1", jenis: "lab_registration", status: "completed" })).toEqual({
      from: "2027-03-01",
      partner_id: "r1",
      order_kind: "lab_registration",
      status: "completed",
    });
  });

  test("waktu bayar selalu WIB", () => {
    expect(waktuBayar("2027-03-01T17:30:00Z")).toEqual({ tanggal: "2 Mar 2027", jam: "00.30 WIB" });
    expect(waktuBayar("bukan waktu").tanggal).toBe("-");
  });
});

describe("klien laporan transaksi", () => {
  test("memanggil daftar, ringkasan, ekspor, dan rekanan lewat BFF dengan token CSRF, saringan, dan cursor", async () => {
    const panggilan: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      panggilan.push(`${r.method} ${u.pathname}${u.search} ${r.headers.get("x-csrf-token") ?? ""}`);
      if (u.pathname.endsWith("/summary")) return json(200, amplop(jumlah));
      if (u.pathname.endsWith("/export")) return json(200, amplop({ filename: "x.csv", csv: "a", row_count: 0 }));
      if (u.pathname.endsWith("/partner-finance")) return json(200, amplopDaftar([{ partner_id: "p2", display_name: "Zeta" }, { partner_id: "p1", display_name: "Alfa" }]));
      return json(200, amplopDaftar([transaksi()], { has_more: true, next_cursor: "c2" }));
    });
    const k = buatKlienLaporan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const s = { dari: "2027-03-01", sampai: "2027-03-31", rekanan: "p1", jenis: "lab_registration", status: "completed" };
    const a = await k.daftar(s, null);
    expect(a.ok && a.data.berikutnya).toBe("c2");
    await k.daftar(SARINGAN_KOSONG, "c2");
    const r = await k.ringkasan(s);
    expect(r.ok && r.data.total_idr).toBe(334440);
    await k.ekspor(SARINGAN_KOSONG);
    const n = await k.rekanan();
    expect(n.ok && n.data.map((p) => p.nama)).toEqual(["Alfa", "Zeta"]);
    expect(panggilan).toEqual([
      "GET /bff/backoffice/v1/patient-transactions?from=2027-03-01&to=2027-03-31&partner_id=p1&order_kind=lab_registration&status=completed&limit=20 c",
      "GET /bff/backoffice/v1/patient-transactions?limit=20&cursor=c2 c",
      "GET /bff/backoffice/v1/patient-transactions/summary?from=2027-03-01&to=2027-03-31&partner_id=p1&order_kind=lab_registration&status=completed c",
      "GET /bff/backoffice/v1/patient-transactions/export c",
      "GET /bff/backoffice/v1/partner-finance c",
    ]);
  });

  test("galat dipilih dari kode dan status; hasil terlalu banyak dikenali; 403 ekspor berbeda dari 403 laporan", async () => {
    expect(galatLaporan(403, amplopGalat(RC.tidakDiizinkan)).pesan).toMatch(/hanya untuk sub-peran Keuangan dan Super Admin/);
    expect(galatLaporan(401, null).pesan).toMatch(/Sesi Anda berakhir/);
    const banyak = galatLaporan(422, amplopGalat(RC.dataTidakValid, [{ field: "$query", code: "out_of_range", message: "x" }]));
    expect(banyak.terlaluBanyak).toBe(true);
    expect(banyak.pesan).toMatch(/Hasil lebih dari 5\.000 transaksi/);
    const biasa = galatLaporan(422, amplopGalat(RC.dataTidakValid, [{ field: "from", code: "invalid_format", message: "x" }]));
    expect(biasa.terlaluBanyak).toBe(false);
    expect(galatLaporan(418, null).pesan).toBe("Permintaan gagal. Coba lagi.");
    const f = vi.fn(() => json(403, amplopGalat(RC.tidakDiizinkan)));
    const k = buatKlienLaporan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const e = await k.ekspor(SARINGAN_KOSONG);
    expect(!e.ok && e.pesan).toBe("Ekspor hanya untuk sub-peran Keuangan.");
    // Batas ekspor (TD-1622): 429 dari server = pesan tunggu, tanpa berkas.
    const dibatasi = buatKlienLaporan("c", {
      fetch: (() => json(429, amplopGalat(RC.terlaluBanyakPermintaan))) as unknown as typeof fetch,
      basis: "http://bff.invalid/bff",
    });
    const d = await dibatasi.ekspor(SARINGAN_KOSONG);
    expect(!d.ok && d.status).toBe(429);
    expect(!d.ok && d.pesan).toBe(PESAN_EKSPOR_DIBATASI);
    // Daftar dan ringkasan tidak memakai pesan ekspor.
    const daftar429 = await dibatasi.daftar(SARINGAN_KOSONG, null);
    expect(!daftar429.ok && daftar429.pesan).toBe("Terlalu banyak permintaan. Coba lagi sebentar lagi.");
    const putus = buatKlienLaporan("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const p = await putus.daftar(SARINGAN_KOSONG, null);
    expect(!p.ok && p.status).toBe(503);
  });
});

describe("layar laporan transaksi pasien", () => {
  test("tabel menampilkan pesanan, metode, komponen harga, biaya metode, dan total; ringkasan dari server; tanpa pelanggaran aksesibilitas", async () => {
    const daftar = vi.fn<KlienLaporan["daftar"]>(() => ok({ item: [transaksi(), vaTransaksi], berikutnya: null }));
    const { container } = render(<LaporanTransaksi csrfToken="c" sekarang={SEKARANG} klien={klienUji({ daftar })} />);
    const tabel = await screen.findByRole("table");
    const baris = within(tabel).getAllByRole("row");
    expect(baris).toHaveLength(3);
    const [, satu, dua] = baris;
    if (satu === undefined || dua === undefined) throw new Error("baris tabel kurang");
    expect(within(satu).getByText("RS-270301-7K2M9Q")).toBeTruthy();
    expect(within(satu).getByText(/Pendaftaran klinik · Klinik Sehat Sentosa/)).toBeTruthy();
    expect(within(satu).getByText("Status: Terkonfirmasi")).toBeTruthy();
    // Desktop dan ringkasan ponsel sama-sama memuat lencana dan nominal sekunder (CSS memilih salah satu per lebar layar).
    expect(within(satu).getAllByText("SIMULASI")).toHaveLength(2);
    expect(within(satu).getByText("MDR QRIS, dari bagian rekanan")).toBeTruthy();
    expect(within(satu).getAllByText("Rp700")).toHaveLength(2);
    expect(within(satu).getAllByText("Rp99.300")).toHaveLength(2);
    expect(within(satu).getByText("Rp110.000")).toBeTruthy();
    expect(within(satu).getByText("1 Mar 2027")).toBeTruthy();
    expect(within(satu).getByText("10.00 WIB")).toBeTruthy();
    expect(within(dua).getAllByText(/Virtual account BCA/)).toHaveLength(2);
    expect(within(dua).queryByText("SIMULASI")).toBeNull();
    expect(within(dua).getByText("Biaya transaksi, dari pasien")).toBeTruthy();
    expect(within(dua).getAllByText("Rp4.440")).toHaveLength(2);
    expect(within(dua).getByText("Status: Dibatalkan pasien")).toBeTruthy();
    expect(within(dua).getByText("Rp224.440")).toBeTruthy();
    // Pola tabel ringkas ponsel (TD-1626): Pesanan dan Total tetap; sisanya berlabel di bawah nomor pesanan.
    periksaTabelRingkas(tabel, {
      tetap: ["Pesanan", "Total dibayar"],
      sembunyi: ["Waktu bayar", "Metode", "Harga rekanan", "Margin", "Biaya metode", "Bagian rekanan"],
      label: ["Dibayar", "Metode", "Harga rekanan", "Margin", "MDR QRIS", "Bagian rekanan"],
    });
    const ponselSatu = satu.querySelector(".rs-ringkas-ponsel");
    const ponselDua = dua.querySelector(".rs-ringkas-ponsel");
    if (!(ponselSatu instanceof HTMLElement) || !(ponselDua instanceof HTMLElement)) throw new Error("ringkasan ponsel tidak ada");
    expect(ponselSatu.textContent).toContain("Dibayar1 Mar 2027, 10.00 WIB");
    expect(ponselSatu.textContent).toContain("MDR QRISRp700");
    expect(ponselSatu.textContent).toContain("Bagian rekananRp99.300");
    // VA: biaya transaksi dibayar pasien, bukan MDR.
    expect([...ponselDua.querySelectorAll("dt")].map((d) => d.textContent)).toContain("Biaya transaksi pasien");
    expect(ponselDua.textContent).toContain("Biaya transaksi pasienRp4.440");
    expect(ponselDua.textContent).not.toContain("MDR QRIS");
    const ringkasan = await screen.findByRole("region", { name: "Ringkasan hasil saringan" });
    expect(within(ringkasan).getByText("Rp334.440")).toBeTruthy();
    expect(within(ringkasan).getByText("Rp30.000")).toBeTruthy();
    expect(within(ringkasan).getByText("Rp299.300")).toBeTruthy();
    expect(within(ringkasan).getByText(/Harga rekanan Rp300\.000 · Biaya transaksi pasien Rp4\.440 · MDR QRIS Rp700/)).toBeTruthy();
    expect(screen.getByText("Belum tersedia di laporan ini")).toBeTruthy();
    expect(screen.getByText("Mode simulasi")).toBeTruthy();
    // Saringan awal = bulan berjalan WIB.
    expect(daftar).toHaveBeenCalledWith({ dari: "2027-03-01", sampai: "2027-03-15", rekanan: "", jenis: "", status: "" }, null);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("Terapkan memuat ulang daftar dan ringkasan dengan saringan baru; periode terbalik ditolak di layar tanpa permintaan", async () => {
    const daftar = vi.fn<KlienLaporan["daftar"]>(() => ok({ item: [transaksi()], berikutnya: null }));
    const ringkasan = vi.fn<KlienLaporan["ringkasan"]>(() => ok(jumlah));
    render(<LaporanTransaksi csrfToken="c" sekarang={SEKARANG} klien={klienUji({ daftar, ringkasan })} />);
    await screen.findByRole("table");
    expect(daftar).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: "lab_registration" } });
    fireEvent.change(screen.getByLabelText("Status pesanan"), { target: { value: "completed" } });
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40" } });
    fireEvent.click(screen.getByRole("button", { name: "Terapkan" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(
        { dari: "2027-03-01", sampai: "2027-03-15", rekanan: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", jenis: "lab_registration", status: "completed" },
        null,
      );
    });
    expect(ringkasan).toHaveBeenCalledTimes(2);
    // Periode terbalik: pesan di isian, tidak ada permintaan baru.
    fireEvent.change(screen.getByLabelText("Dari tanggal"), { target: { value: "2027-03-20" } });
    fireEvent.click(screen.getByRole("button", { name: "Terapkan" }));
    expect(await screen.findByText("Tanggal akhir tidak boleh sebelum tanggal awal.")).toBeTruthy();
    expect(daftar).toHaveBeenCalledTimes(2);
    // Atur ulang kembali ke bulan berjalan tanpa saringan lain.
    fireEvent.click(screen.getByRole("button", { name: "Atur ulang" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith({ dari: "2027-03-01", sampai: "2027-03-15", rekanan: "", jenis: "", status: "" }, null);
    });
    expect(screen.queryByText("Tanggal akhir tidak boleh sebelum tanggal awal.")).toBeNull();
  });

  test("Muat lebih banyak menambah halaman berikutnya; daftar rekanan yang gagal menyembunyikan saringan rekanan", async () => {
    const daftar = vi.fn((_s: unknown, cursor: string | null) =>
      cursor === null
        ? ok({ item: [transaksi()], berikutnya: "c2" })
        : ok({ item: [vaTransaksi], berikutnya: null }),
    );
    render(
      <LaporanTransaksi
        csrfToken="c"
        sekarang={SEKARANG}
        klien={klienUji({ daftar, rekanan: () => Promise.resolve(galatLaporan(403, null)) })}
      />,
    );
    await screen.findByRole("table");
    expect(screen.queryByLabelText("Rekanan")).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("RS-270301-8M3N0R")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith(expect.anything(), "c2");
    expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(3);
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  test("Ekspor CSV mengunduh isi dari server dan menyatakan unduhan tercatat; galat ekspor tampil", async () => {
    const unduh = vi.fn();
    const ekspor = vi.fn<KlienLaporan["ekspor"]>(() => ok({ filename: "transaksi-pasien-20270301T030000Z.csv", csv: "﻿nomor\r\n", row_count: 2 }));
    render(<LaporanTransaksi csrfToken="c" sekarang={SEKARANG} unduh={unduh} klien={klienUji({ ekspor })} />);
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Ekspor CSV" }));
    expect(await screen.findByText("transaksi-pasien-20270301T030000Z.csv diunduh (2 transaksi). Unduhan ini tercatat di audit log.")).toBeTruthy();
    expect(unduh).toHaveBeenCalledWith("transaksi-pasien-20270301T030000Z.csv", "﻿nomor\r\n");
    expect(ekspor).toHaveBeenCalledWith({ dari: "2027-03-01", sampai: "2027-03-15", rekanan: "", jenis: "", status: "" });
    cleanup();
    const gagal = vi.fn();
    render(
      <LaporanTransaksi
        csrfToken="c"
        sekarang={SEKARANG}
        unduh={gagal}
        klien={klienUji({ ekspor: () => Promise.resolve(galatLaporan(422, amplopGalat(RC.dataTidakValid, [{ field: "$query", code: "out_of_range", message: "x" }]))) })}
      />,
    );
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Ekspor CSV" }));
    expect(await screen.findByText("Ekspor gagal")).toBeTruthy();
    expect(screen.getAllByText(/Hasil lebih dari 5\.000 transaksi/).length).toBeGreaterThan(0);
    expect(gagal).not.toHaveBeenCalled();
  });

  test("ringkasan terlalu banyak tidak menyembunyikan daftar; kosong dan galat 403 tampil dengan pesan dari kode", async () => {
    render(
      <LaporanTransaksi
        csrfToken="c"
        sekarang={SEKARANG}
        klien={klienUji({
          ringkasan: () => Promise.resolve(galatLaporan(422, amplopGalat(RC.dataTidakValid, [{ field: "$query", code: "out_of_range", message: "x" }]))),
        })}
      />,
    );
    expect(await screen.findByText("Ringkasan tidak dapat ditampilkan")).toBeTruthy();
    expect(await screen.findByRole("table")).toBeTruthy();
    cleanup();
    render(<LaporanTransaksi csrfToken="c" sekarang={SEKARANG} klien={klienUji({ daftar: () => ok({ item: [], berikutnya: null }) })} />);
    expect(await screen.findByText("Tidak ada transaksi pada saringan ini")).toBeTruthy();
    cleanup();
    render(
      <LaporanTransaksi
        csrfToken="c"
        sekarang={SEKARANG}
        klien={klienUji({
          daftar: () => Promise.resolve(galatLaporan(403, amplopGalat(RC.tidakDiizinkan))),
          ringkasan: () => Promise.resolve(galatLaporan(403, amplopGalat(RC.tidakDiizinkan))),
        })}
      />,
    );
    expect((await screen.findAllByText(/hanya untuk sub-peran Keuangan dan Super Admin/)).length).toBeGreaterThan(0);
    expect(screen.queryByRole("table")).toBeNull();
  });
});
