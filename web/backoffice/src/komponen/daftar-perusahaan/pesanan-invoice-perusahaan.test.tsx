import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienDaftarPerusahaan, galatDaftarPerusahaan, type KlienDaftarPerusahaan } from "../../lib/daftar-perusahaan/klien.ts";
import {
  labelJumlahPeserta,
  teksPelaksanaan,
  type DaftarHr,
  type InvoicePerusahaan,
  type PesananPerusahaan,
  type RingkasanPerusahaan,
} from "../../lib/daftar-perusahaan/model.ts";
import { DaftarPerusahaan } from "./DaftarPerusahaan.tsx";

// US-1916 AC1 "(setelah pemesanan tersedia) pesanan dan invoice" (TD-643): panel Daftar perusahaan Verifikator.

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

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

const perusahaan = (o: Partial<RingkasanPerusahaan> = {}): RingkasanPerusahaan => ({
  corporate_client_id: ID,
  legal_name: "PT Sinar Contoh Nusantara",
  nib_masked: "************0001",
  status: "active",
  origin: "self_registered",
  submitted_at: "2026-11-18T03:00:00Z",
  created_at: "2026-11-18T01:00:00Z",
  hr_member_count: 1,
  ...o,
});

const daftarHr: DaftarHr = {
  company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status: "active" },
  active_super_admins: 1,
  members: [{ corporate_member_id: "m1", display_name: "Sari Datauji", email_masked: "s***@contoh.co.id", role: "super_admin", account_active: true }],
};

const pesanan = (o: Partial<PesananPerusahaan> = {}): PesananPerusahaan => ({
  corporate_order_id: "o1",
  created_at: "2026-12-10T02:00:00Z",
  status: "awaiting_payment",
  service_name: "Paket MCU Dasar Datauji",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Datauji",
  location_kind: "onsite",
  participant_count: 12,
  schedule_starts_at: null,
  schedule_time_zone: null,
  ...o,
});

const invoice = (o: Partial<InvoicePerusahaan> = {}): InvoicePerusahaan => ({
  b2b_invoice_id: "i1",
  invoice_number: "IV-261210-7K3QXP",
  corporate_order_id: "o1",
  service_name: "Paket MCU Dasar Datauji",
  status: "issued",
  issue_date: "2026-12-10",
  due_date: "2026-12-24",
  total_idr: 3052500,
  replaces_invoice_number: null,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const halaman = <T,>(items: readonly T[], nextCursor: string | null = null) => ok({ items, hasMore: nextCursor !== null, nextCursor });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienDaftarPerusahaan>): KlienDaftarPerusahaan => ({
  daftar: () => halaman([perusahaan(), perusahaan({ corporate_client_id: ID2, legal_name: "PT Kedua Datauji" })]),
  daftarHr: () => ok(daftarHr),
  riwayatStatus: () => ok({ status: "active" as const, items: [] }),
  pesanan: () => halaman<PesananPerusahaan>([]),
  invoice: () => halaman<InvoicePerusahaan>([]),
  nonaktifkan: tidakDipakai,
  aktifkanKembali: tidakDipakai,
  ...o,
});
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

async function bukaPanel(k: KlienDaftarPerusahaan, nama = "PT Sinar Contoh Nusantara"): Promise<HTMLElement> {
  render(<DaftarPerusahaan csrfToken="c" klien={k} />);
  fireEvent.click(await screen.findByRole("button", { name: `Buka ${nama}` }));
  return screen.findByRole("region", { name: "Detail perusahaan" });
}

describe("model dan klien pesanan/invoice perusahaan", () => {
  // trace: US-1916 AC1 (kolom Pelaksanaan sama dengan web korporat, KEPUTUSAN-1808)
  test("teks pelaksanaan menurut status; jadwal memakai zona lokasi; jumlah peserta", () => {
    const fmt = (iso: string, zona: string) => `${iso}@${zona}`;
    expect(teksPelaksanaan(pesanan(), fmt)).toBe("Menunggu jadwal");
    expect(teksPelaksanaan(pesanan({ status: "paid_awaiting_schedule" }), fmt)).toBe("Menunggu jadwal");
    expect(teksPelaksanaan(pesanan({ status: "cancelled" }), fmt)).toBe("Tidak dilaksanakan");
    expect(teksPelaksanaan(pesanan({ status: "closed_manually" }), fmt)).toBe("Tidak dilaksanakan");
    expect(
      teksPelaksanaan(pesanan({ status: "scheduled", schedule_starts_at: "2027-01-20T01:00:00Z", schedule_time_zone: "Asia/Makassar" }), fmt),
    ).toBe("2027-01-20T01:00:00Z@Asia/Makassar");
    // Terjadwal tanpa jadwal di respons tidak ditebak.
    expect(teksPelaksanaan(pesanan({ status: "scheduled" }), fmt)).toBe("-");
    expect(labelJumlahPeserta(12)).toBe("12 peserta");
  });

  // trace: US-1916 AC1 (pesanan dan invoice satu perusahaan lewat BFF)
  test("klien: pesanan dan invoice lewat BFF dengan token CSRF, 5 per muatan, cursor diteruskan", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      return u.pathname.endsWith("/orders")
        ? json(200, amplopDaftar([pesanan()], { has_more: true, next_cursor: "p1" }))
        : json(200, amplopDaftar([invoice()]));
    });
    const k = buatKlienDaftarPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const p = await k.pesanan(ID);
    expect(p.ok && p.data).toEqual({ items: [pesanan()], hasMore: true, nextCursor: "p1" });
    await k.pesanan(ID, "p1");
    const i = await k.invoice(ID);
    expect(i.ok && i.data.items[0]?.invoice_number).toBe("IV-261210-7K3QXP");
    expect(dipanggil).toEqual([
      `GET /bff/backoffice/v1/corporate-clients/${ID}/orders?limit=5 csrf=c`,
      `GET /bff/backoffice/v1/corporate-clients/${ID}/orders?limit=5&cursor=p1 csrf=c`,
      `GET /bff/backoffice/v1/corporate-clients/${ID}/invoices?limit=5 csrf=c`,
    ]);
  });

  // trace: US-1916 AC3 (403 sub-peran lain), coding-standards §3.5 (teks dari kode, bukan isi mentah)
  test("galat pesanan/invoice: teks dari status, isi respons mentah tidak tampil", async () => {
    const f = vi.fn(() => json(403, amplopGalat("2003", undefined, "RAHASIA-MENTAH")));
    const k = buatKlienDaftarPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    for (const h of [await k.pesanan(ID), await k.invoice(ID)]) {
      expect(!h.ok && h.status).toBe(403);
      expect(!h.ok && h.pesan).toContain("Verifikator");
      expect(!h.ok && h.pesan).not.toContain("RAHASIA");
    }
  });
});

describe("panel Daftar perusahaan: pesanan dan invoice", () => {
  // trace: US-1916 AC1 (pesanan dan invoice di panel; tanpa harga per peserta, data peserta, ringkasan, hasil)
  test("tabel pesanan dan invoice dengan status bertulisan; tanpa pelanggaran a11y", async () => {
    const pesananFn = vi.fn(() =>
      halaman([
        pesanan({ corporate_order_id: "o3", status: "scheduled", schedule_starts_at: "2027-01-20T01:00:00Z", schedule_time_zone: "Asia/Makassar" }),
        pesanan(),
        pesanan({ corporate_order_id: "o2", status: "cancelled", participant_count: 30, service_name: "Vaksinasi Datauji" }),
      ]),
    );
    const invoiceFn = vi.fn(() =>
      halaman([
        invoice(),
        invoice({ b2b_invoice_id: "i2", invoice_number: "IV-261120-AAAAAA", status: "overdue", due_date: "2026-12-04", total_idr: 1221000 }),
        invoice({ b2b_invoice_id: "i3", invoice_number: "IV-261121-BBBBBB", status: "paid", replaces_invoice_number: "IV-261120-AAAAAA" }),
      ]),
    );
    const panel = await bukaPanel(klien({ pesanan: pesananFn, invoice: invoiceFn }));
    const tp = await within(panel).findByRole("table", { name: /Pesanan PT Sinar/ });
    expect(pesananFn).toHaveBeenCalledWith(ID, undefined);
    expect(invoiceFn).toHaveBeenCalledWith(ID, undefined);
    const bp = within(tp).getAllByRole("row");
    expect(bp).toHaveLength(4);
    expect(bp[1]?.textContent).toContain("Klinik Sehat Datauji · 12 peserta");
    expect(bp[1]?.textContent).toContain("Rabu, 20 Januari 2027 · 09.00 WITA");
    expect(bp[1]?.textContent).toContain("Terjadwal");
    expect(bp[2]?.textContent).toContain("Menunggu jadwal");
    expect(bp[2]?.textContent).toContain("Menunggu pembayaran");
    expect(bp[3]?.textContent).toContain("Tidak dilaksanakan");
    expect(bp[3]?.textContent).toContain("Dibatalkan");
    const ti = await within(panel).findByRole("table", { name: /Invoice PT Sinar/ });
    const bi = within(ti).getAllByRole("row");
    expect(bi).toHaveLength(4);
    expect(bi[1]?.textContent).toContain("IV-261210-7K3QXP");
    expect(bi[1]?.textContent).toContain("jatuh tempo 24 Des 2026");
    expect(bi[1]?.textContent).toMatch(/Rp\s?3\.052\.500/);
    expect(bi[1]?.textContent).toContain("Terbit");
    expect(bi[2]?.textContent).toContain("Lewat jatuh tempo");
    expect(bi[3]?.textContent).toContain("Pengganti IV-261120-AAAAAA");
    expect(bi[3]?.textContent).toContain("Lunas");
    expect(document.body.textContent).not.toMatch(/NPWP \d|rekening|ringkasan peserta|hasil peserta/i);
    expect(within(panel).queryByRole("button", { name: /Muat (pesanan|invoice) lainnya/ })).toBeNull();
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });

  test("muat pesanan lainnya memakai cursor; gagal muat invoice tampil tanpa menghalangi anggota HR", async () => {
    const pesananFn = vi.fn((_id: string, c?: string) =>
      c === undefined ? halaman([pesanan()], "p1") : halaman([pesanan({ corporate_order_id: "o9", service_name: "Paket Lab Datauji" })]),
    );
    const panel = await bukaPanel(klien({ pesanan: pesananFn, invoice: () => Promise.resolve(galatDaftarPerusahaan(503, null)) }));
    fireEvent.click(await within(panel).findByRole("button", { name: "Muat pesanan lainnya" }));
    expect(await within(panel).findByText("Paket Lab Datauji")).toBeTruthy();
    expect(pesananFn).toHaveBeenLastCalledWith(ID, "p1");
    expect(within(panel).getByText("Paket MCU Dasar Datauji")).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Muat pesanan lainnya" })).toBeNull();
    expect(within(panel).getByText("Invoice gagal dimuat")).toBeTruthy();
    expect(within(panel).getByText(/Layanan sedang tidak tersedia/)).toBeTruthy();
    expect(within(panel).getByRole("table", { name: /Anggota HR/ })).toBeTruthy();
  });

  test("perusahaan tanpa pesanan: teks kosong untuk pesanan dan invoice", async () => {
    const panel = await bukaPanel(klien({}));
    expect(await within(panel).findByText("Perusahaan ini belum pernah memesan layanan.")).toBeTruthy();
    expect(await within(panel).findByText("Belum ada invoice untuk perusahaan ini.")).toBeTruthy();
  });

  test("ganti perusahaan: pesanan perusahaan sebelumnya yang datang terlambat tidak tampil di panel baru", async () => {
    let lepas: (v: Awaited<ReturnType<KlienDaftarPerusahaan["pesanan"]>>) => void = () => undefined;
    const lambat = new Promise<Awaited<ReturnType<KlienDaftarPerusahaan["pesanan"]>>>((r) => {
      lepas = r;
    });
    render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({ pesanan: (id) => (id === ID ? lambat : halaman([pesanan({ service_name: "Paket Kedua Datauji" })])) })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    fireEvent.click(screen.getByRole("button", { name: "Buka PT Kedua Datauji" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText("Paket Kedua Datauji")).toBeTruthy();
    lepas({ ok: true, data: { items: [pesanan({ service_name: "Paket Pertama Datauji" })], hasMore: false, nextCursor: null } });
    await new Promise((r) => setTimeout(r, 0));
    expect(within(panel).queryByText("Paket Pertama Datauji")).toBeNull();
  });
});
