import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { KlienBeranda, RingkasanBeranda, RingkasanPesanan, Saya } from "../../lib/beranda/klien.ts";
import { galat } from "../../lib/hr/klien.ts";
import type { KlienVerifikasi } from "../../lib/verifikasi/klien.ts";
import { PenyediaSaya } from "../KonteksSaya.tsx";
import { Beranda } from "./Beranda.tsx";
import { DasborBeranda } from "./DasborBeranda.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));

afterEach(() => {
  cleanup();
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galat(status, kode === undefined ? {} : amplopGalat(kode)));
const SELAMANYA = () => new Promise<never>(() => undefined);

/** Senin 7 Desember 2026, 08.30 WIB. */
const PAGI = () => new Date("2026-12-07T01:30:00Z");

const SAYA: Saya = { company: { legal_name: "PT Contoh Sintetis", status: "active" }, hr: { full_name: "Rina Kusuma", member_role: "super_admin" } };

const KOSONG: RingkasanBeranda = {
  as_of_date: "2026-12-07",
  unpaid_invoices: { count: 0, total_idr: 0, overdue_count: 0, nearest_due_date: null, items: [] },
  orders: { awaiting_payment: 0, paid_awaiting_schedule: 0, scheduled: 0, completed: 0, cancelled: 0, closed_manually: 0 },
  order_value_this_year: { year: 2026, total_idr: 0 },
  participants: { active_count: 0, group_count: 0 },
  hr_team: { active_count: 1 },
};

const invoice = (o: Partial<RingkasanBeranda["unpaid_invoices"]["items"][number]> = {}): RingkasanBeranda["unpaid_invoices"]["items"][number] => ({
  b2b_invoice_id: "019b0000-0000-7000-8000-000000000001",
  invoice_number: "INV-RS-2026-000101",
  corporate_order_id: "019b0000-0000-7000-8000-0000000000a1",
  service_name: "Paket MCU dasar",
  due_date: "2026-12-04",
  total_idr: 18_315_000,
  status: "overdue",
  ...o,
});

const ISI: RingkasanBeranda = {
  ...KOSONG,
  unpaid_invoices: {
    count: 2,
    total_idr: 30_525_000,
    overdue_count: 1,
    nearest_due_date: "2026-12-04",
    items: [invoice(), invoice({ b2b_invoice_id: "019b0000-0000-7000-8000-000000000002", invoice_number: "INV-RS-2026-000102", service_name: "Vaksin influenza", due_date: "2026-12-14", total_idr: 12_210_000, status: "issued" })],
  },
  orders: { awaiting_payment: 2, paid_awaiting_schedule: 1, scheduled: 1, completed: 3, cancelled: 0, closed_manually: 0 },
  order_value_this_year: { year: 2026, total_idr: 85_470_000 },
  participants: { active_count: 1240, group_count: 6 },
  hr_team: { active_count: 3 },
};

const PESANAN: readonly RingkasanPesanan[] = [
  {
    corporate_order_id: "019b0000-0000-7000-8000-0000000000a1",
    created_at: "2026-12-01T03:00:00Z",
    status: "awaiting_payment",
    service_name: "Paket MCU dasar",
    package_kind: "mass_mcu",
    partner_name: "Klinik Sehat Sentosa",
    location_kind: "partner_site",
    participant_count: 25,
  },
];

/** Bagian (`<section>`) tempat judul berada. */
function bagian(judul: HTMLElement): HTMLElement {
  const s = judul.closest("section");
  if (s === null) throw new Error("judul tidak di dalam section");
  return s;
}

function klien(o: Partial<KlienBeranda> = {}): KlienBeranda {
  return { saya: () => ok(SAYA), ringkasan: () => ok(ISI), pesananTerbaru: () => ok(PESANAN), ...o };
}

function tampil(k: KlienBeranda, opsi: { readonly arahkan?: (u: string) => void } = {}) {
  return render(
    <PenyediaSaya csrfToken="t" klien={k}>
      <main>
        <DasborBeranda csrfToken="t" klien={k} sekarang={PAGI} {...opsi} />
      </main>
    </PenyediaSaya>,
  );
}

describe("DasborBeranda: perusahaan Aktif dengan data (KEPUTUSAN-1439, ringkasan A)", () => {
  test("salam dengan nama HR, tanggal WIB dari server, dan nama perusahaan; dua aksi utama", async () => {
    tampil(klien());
    expect(await screen.findByRole("heading", { level: 1, name: "Selamat pagi, Rina" })).toBeDefined();
    expect(await screen.findByText("Senin, 7 Desember 2026 · PT Contoh Sintetis")).toBeDefined();
    expect(screen.getByRole("link", { name: "Buat pesanan" }).getAttribute("href")).toBe("/pesanan/baru");
    expect(screen.getByRole("link", { name: "Kelola peserta" }).getAttribute("href")).toBe("/peserta");
  });

  test("perlu tindakan: total invoice belum dibayar dengan jatuh tempo terdekat, pesanan menunggu pembayaran", async () => {
    tampil(klien());
    const b = within(bagian(await screen.findByRole("heading", { level: 2, name: "Perlu tindakan" })));
    expect(await b.findByText("Rp30.525.000")).toBeDefined();
    expect(b.getByText("2 invoice · jatuh tempo terdekat 4 Des 2026")).toBeDefined();
    expect(b.getByText("Menunggu pembayaran").closest("li")?.textContent).toContain("2pesanan");
    expect(b.getByRole("link", { name: "Lihat tagihan" }).getAttribute("href")).toBe("/tagihan");
  });

  test("ringkasan: peserta dan grup, pesanan per status, nilai pesanan tahun ini, Tim HR dengan 'Undang rekan HR'", async () => {
    tampil(klien());
    const b = within(bagian(await screen.findByRole("heading", { level: 2, name: "Ringkasan" })));
    expect(await b.findByText("1.240")).toBeDefined();
    expect(b.getByText("dalam 6 grup")).toBeDefined();
    expect(b.getByText("7")).toBeDefined();
    expect(b.getByText("2 menunggu pembayaran · 1 lunas, menunggu jadwal · 1 terjadwal · 3 selesai")).toBeDefined();
    expect(b.getByText("Nilai pesanan 2026")).toBeDefined();
    expect(b.getByText("Rp85.470.000")).toBeDefined();
    expect(b.getByText("Tim HR").closest("li")?.textContent).toContain("3HR aktif");
    expect(b.getByRole("link", { name: "Undang rekan HR" }).getAttribute("href")).toBe("/kelola-hr");
  });

  test("satu invoice lewat jatuh tempo → peringatan menaut ke invoice itu", async () => {
    tampil(klien());
    expect(await screen.findByText("1 invoice lewat jatuh tempo")).toBeDefined();
    const tautan = screen.getByRole("link", { name: "Lihat invoice" });
    expect(tautan.getAttribute("href")).toContain("INV-RS-2026-000101");
    expect(screen.getByText(/INV-RS-2026-000101 untuk Paket MCU dasar jatuh tempo Jumat, 4 Desember 2026/)).toBeDefined();
  });

  test("beberapa invoice lewat jatuh tempo → peringatan umum menaut ke Tagihan", async () => {
    const r: RingkasanBeranda = { ...ISI, unpaid_invoices: { ...ISI.unpaid_invoices, overdue_count: 2 } };
    tampil(klien({ ringkasan: () => ok(r) }));
    expect(await screen.findByText("2 invoice lewat jatuh tempo")).toBeDefined();
    expect(screen.queryByRole("link", { name: "Lihat invoice" })).toBeNull();
  });

  test("pesanan terbaru dan invoice perlu dibayar dengan total; tautan ke halaman yang ada", async () => {
    tampil(klien());
    const pesanan = within(bagian(await screen.findByRole("heading", { level: 2, name: "Pesanan terbaru" })));
    expect(await pesanan.findByRole("link", { name: "Paket MCU dasar" })).toBeDefined();
    expect(pesanan.getByText("Klinik Sehat Sentosa")).toBeDefined();
    const inv = within(bagian(screen.getByRole("heading", { level: 2, name: "Invoice perlu dibayar" })));
    expect(inv.getByRole("link", { name: "INV-RS-2026-000102" })).toBeDefined();
    expect(inv.getByText("Lewat jatuh tempo")).toBeDefined();
    expect(inv.getByText("Total belum dibayar").parentElement?.textContent).toContain("Rp30.525.000");
  });

  test("invoice lebih banyak dari yang ditampilkan → keterangan berapa yang tampil", async () => {
    const r: RingkasanBeranda = { ...ISI, unpaid_invoices: { ...ISI.unpaid_invoices, count: 9 } };
    tampil(klien({ ringkasan: () => ok(r) }));
    expect(await screen.findByText("2 dari 9 invoice ditampilkan, jatuh tempo terdekat dulu.")).toBeDefined();
  });

  test("tiga kartu layanan menaut ke kelompok jenis paket di katalog", async () => {
    tampil(klien());
    await screen.findByText("Rp30.525.000", { selector: ".kp-ubin__nilai" });
    expect(screen.getByRole("link", { name: "Pilih layanan Medical check-up" }).getAttribute("href")).toBe("/katalog#jenis-mass_mcu");
    expect(screen.getByRole("link", { name: "Pilih layanan Vaksinasi karyawan" }).getAttribute("href")).toBe("/katalog#jenis-mass_vaccination");
    expect(screen.getByRole("link", { name: "Pilih layanan Pemeriksaan lab" }).getAttribute("href")).toBe("/katalog#jenis-mass_lab");
  });

  test("tanpa data kesehatan (BR-143): tidak ada hasil pemeriksaan, diagnosis, atau kehadiran", async () => {
    tampil(klien());
    await screen.findByText("Rp85.470.000");
    const teks = document.body.textContent.replace("tidak menampilkan hasil pemeriksaan, diagnosis, atau data kesehatan", "");
    expect(teks).not.toMatch(/hasil pemeriksaan|diagnosis|hadir|kehadiran/i);
  });
});

describe("DasborBeranda: keadaan kosong, memuat, dan galat", () => {
  test("perusahaan baru: angka nol, pesan 'tidak ada yang menunggu', daftar kosong dengan ajakan ke katalog", async () => {
    tampil(klien({ ringkasan: () => ok(KOSONG), pesananTerbaru: () => ok([]) }));
    expect(await screen.findByText("Tidak ada invoice atau pesanan yang menunggu pembayaran.")).toBeDefined();
    expect(screen.getByText("Belum ada pesanan", { selector: "p" })).toBeDefined();
    expect(screen.getByRole("heading", { level: 3, name: "Belum ada pesanan" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Lihat katalog" }).getAttribute("href")).toBe("/katalog");
    expect(screen.getByRole("heading", { level: 3, name: "Tidak ada invoice yang perlu dibayar" })).toBeDefined();
    expect(screen.queryByText(/lewat jatuh tempo/)).toBeNull();
  });

  test("memuat: hero dan aksi tampil, angka belum ada", () => {
    tampil(klien({ saya: SELAMANYA, ringkasan: SELAMANYA, pesananTerbaru: SELAMANYA }));
    expect(screen.getByRole("heading", { level: 1, name: "Selamat pagi" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Buat pesanan" })).toBeDefined();
    expect(document.querySelectorAll(".kp-ubin")).toHaveLength(0);
  });

  test("nama HR tidak ada → salam tanpa nama, kicker hanya tanggal (tidak dikarang)", async () => {
    tampil(klien({ saya: () => gagal(503) }));
    expect(await screen.findByText("Senin, 7 Desember 2026")).toBeDefined();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Selamat pagi");
  });

  test("negatif: ringkasan gagal (503) → pesan dengan 'Coba lagi' tanpa angka; coba lagi memuat ulang", async () => {
    const ringkasan = vi.fn<KlienBeranda["ringkasan"]>().mockImplementationOnce(() => gagal(503)).mockImplementation(() => ok(ISI));
    tampil(klien({ ringkasan }));
    expect(await screen.findByText("Ringkasan belum bisa dimuat")).toBeDefined();
    expect(screen.queryByRole("heading", { level: 2, name: "Perlu tindakan" })).toBeNull();
    expect(screen.queryByRole("heading", { level: 2, name: "Invoice perlu dibayar" })).toBeNull();
    expect(document.body.textContent).not.toMatch(/Rp\d/);
    fireEvent.click(screen.getByRole("button", { name: "Coba lagi" }));
    expect(await screen.findByText("Rp85.470.000")).toBeDefined();
    expect(ringkasan).toHaveBeenCalledTimes(2);
  });

  test("negatif: 403 dari ringkasan → pesan umum, bukan 'menu belum dapat dipakai'", async () => {
    tampil(klien({ ringkasan: () => gagal(403, RC.tidakDiizinkan) }));
    expect(await screen.findByText("Ringkasan belum bisa ditampilkan. Coba lagi beberapa saat lagi.")).toBeDefined();
    expect(document.body.textContent).not.toMatch(/belum dapat dipakai/i);
  });

  test("negatif: pesanan terbaru gagal → galat di kartu itu saja, ringkasan tetap tampil", async () => {
    tampil(klien({ pesananTerbaru: () => gagal(503) }));
    expect(await screen.findByText("Pesanan terbaru tidak dapat dimuat")).toBeDefined();
    expect(screen.getByText("Rp85.470.000")).toBeDefined();
  });

  test("negatif: sesi berakhir (401) → dialihkan ke /auth/login", async () => {
    const arahkan = vi.fn();
    tampil(klien({ ringkasan: () => gagal(401, RC.belumLogin) }), { arahkan });
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/auth/login");
    });
  });

  test("negatif: akun nonaktif (401 2004) → layar akun nonaktif tanpa dasbor", async () => {
    tampil(klien({ ringkasan: () => gagal(401, RC.akunNonaktif) }));
    expect(await screen.findByRole("heading", { level: 1, name: "Akun nonaktif" })).toBeDefined();
    expect(screen.queryByRole("link", { name: "Buat pesanan" })).toBeNull();
  });
});

describe("Beranda: hanya perusahaan Aktif yang mendapat dasbor", () => {
  const verifikasi = (muat: KlienVerifikasi["muat"]): KlienVerifikasi => {
    const tak = () => Promise.reject(new Error("tidak dipakai"));
    return { muat, unggah: tak, urlUnduh: tak, ajukanUlang: tak, koreksiDanAjukanUlang: tak };
  };

  test("Aktif (3112) → dasbor", async () => {
    render(<Beranda csrfToken="t" klien={verifikasi(() => ok({ jenis: "aktif" }))} klienBeranda={klien()} sekarang={PAGI} />);
    expect(await screen.findByRole("heading", { level: 2, name: "Perlu tindakan" })).toBeDefined();
  });

  test("negatif: belum Aktif → ringkasan dasbor tidak pernah diminta", async () => {
    const ringkasan = vi.fn<KlienBeranda["ringkasan"]>(() => ok(ISI));
    const muatan = {
      jenis: "dokumen" as const,
      ringkasan: {
        status: "pending_verification" as const,
        submission_round: 1,
        complete: false,
        rejection_reason: null,
        company: { legal_name: "PT Contoh Sintetis", nib: "1234567890123", npwp: "0123456789012345", office_address: "Jl. Contoh No. 1", office_phone: "021-0000000", submitted_at: "2027-03-01T01:15:00Z" },
        documents: [],
      },
    };
    render(<Beranda csrfToken="t" klien={verifikasi(() => ok(muatan))} klienBeranda={klien({ ringkasan })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Beranda" })).toBeDefined();
    await screen.findByRole("heading", { level: 2 });
    expect(ringkasan).not.toHaveBeenCalled();
    expect(screen.queryByText("Perlu tindakan")).toBeNull();
  });
});
