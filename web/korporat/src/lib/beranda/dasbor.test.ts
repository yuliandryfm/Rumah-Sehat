import { describe, expect, test } from "vitest";
import {
  formatAngka,
  formatTanggalHari,
  formatTanggalPendek,
  identitasHr,
  jamWib,
  jumlahPesanan,
  kartuPerusahaan,
  rincianPesanan,
  salam,
  sapaan,
} from "./dasbor.ts";
import type { RingkasanBeranda, Saya } from "./klien.ts";

const saya = (o: { status?: string; nama?: string | null } = {}): Saya =>
  ({ company: { legal_name: "PT Contoh Sintetis", status: o.status ?? "active" }, hr: { full_name: o.nama === undefined ? "Rina Kusuma" : o.nama } }) as Saya;

const pesanan = (o: Partial<RingkasanBeranda["orders"]> = {}): RingkasanBeranda["orders"] => ({
  awaiting_payment: 0,
  paid_awaiting_schedule: 0,
  scheduled: 0,
  completed: 0,
  cancelled: 0,
  closed_manually: 0,
  ...o,
});

describe("format tanggal (tanggal WIB dari server, tanpa zona waktu peramban)", () => {
  test.each([
    ["2026-12-07", "Senin, 7 Desember 2026"],
    ["2027-03-01", "Senin, 1 Maret 2027"],
    ["2026-12-13", "Minggu, 13 Desember 2026"],
  ])("%s → %s", (t, hasil) => {
    expect(formatTanggalHari(t)).toBe(hasil);
  });

  test("tanggal pendek", () => {
    expect(formatTanggalPendek("2026-12-04")).toBe("4 Des 2026");
    expect(formatTanggalPendek("2027-01-31")).toBe("31 Jan 2027");
  });

  test("negatif: format tak dikenal tampil apa adanya, tidak dikarang", () => {
    expect(formatTanggalHari("kemarin")).toBe("kemarin");
    expect(formatTanggalPendek("2026-13-01")).toBe("2026-13-01");
  });
});

describe("salam menurut jam WIB", () => {
  test("jam WIB dari instan UTC", () => {
    expect(jamWib(new Date("2026-12-07T01:30:00Z"))).toBe(8);
    expect(jamWib(new Date("2026-12-07T17:00:00Z"))).toBe(0);
  });

  test.each([
    [4, "Selamat pagi"],
    [10, "Selamat pagi"],
    [11, "Selamat siang"],
    [14, "Selamat siang"],
    [15, "Selamat sore"],
    [17, "Selamat sore"],
    [18, "Selamat malam"],
    [3, "Selamat malam"],
  ])("jam %i → %s", (jam, hasil) => {
    expect(salam(jam)).toBe(hasil);
  });

  test("sapaan memakai kata pertama nama; tanpa nama = salam saja", () => {
    expect(sapaan(8, "Rina Kusuma")).toBe("Selamat pagi, Rina");
    expect(sapaan(8, "  ")).toBe("Selamat pagi");
    expect(sapaan(20, null)).toBe("Selamat malam");
    expect(sapaan(20, undefined)).toBe("Selamat malam");
  });
});

describe("kartu perusahaan dan identitas HR (TD-500)", () => {
  test.each([
    ["active", "Aktif"],
    ["pending_verification", "Menunggu verifikasi"],
    ["rejected", "Ditolak"],
  ])("status %s → badge %s", (status, label) => {
    const k = kartuPerusahaan(saya({ status }));
    expect(k.nama).toBe("PT Contoh Sintetis");
    expect(k.status.label).toBe(label);
  });

  test("negatif: status tak dikenal → label netral, bukan 'Aktif'", () => {
    expect(kartuPerusahaan(saya({ status: "suspended" })).status).toEqual({ label: "Status belum diketahui", tone: "neutral" });
  });

  test("identitas hanya bila nama ada", () => {
    expect(identitasHr(saya())).toEqual({ nama: "Rina Kusuma" });
    expect(identitasHr(saya({ nama: null }))).toBeUndefined();
    expect(identitasHr(saya({ nama: "   " }))).toBeUndefined();
  });
});

describe("angka pesanan dari hitungan server", () => {
  test("jumlah dan rincian per status (urutan UP-80, yang nol tidak disebut)", () => {
    const o = pesanan({ awaiting_payment: 2, scheduled: 1, cancelled: 3 });
    expect(jumlahPesanan(o)).toBe(6);
    expect(rincianPesanan(o)).toBe("2 menunggu pembayaran · 1 terjadwal · 3 dibatalkan");
  });

  // trace: US-1925 AC9 (pesanan "Ditutup manual" ikut dihitung dan disebut)
  test("pesanan ditutup manual ikut dihitung", () => {
    const o = pesanan({ scheduled: 1, closed_manually: 2 });
    expect(jumlahPesanan(o)).toBe(3);
    expect(rincianPesanan(o)).toBe("1 terjadwal · 2 ditutup manual");
  });

  test("tanpa pesanan", () => {
    expect(jumlahPesanan(pesanan())).toBe(0);
    expect(rincianPesanan(pesanan())).toBe("Belum ada pesanan");
  });

  test("pemisah ribuan titik", () => {
    expect(formatAngka(0)).toBe("0");
    expect(formatAngka(1240)).toBe("1.240");
    expect(formatAngka(1234567)).toBe("1.234.567");
    expect(formatAngka(-5000)).toBe("-5.000");
  });
});
