import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienInvoice, galatInvoice, type HasilPengganti, type InvoiceKorporat, type KlienInvoice } from "../../lib/invoice/klien.ts";
import { ALASAN_BATAL, dapatDiganti, labelStatusInvoice, saringanStatusDariUrl } from "../../lib/invoice/model.ts";
import { DaftarInvoiceKorporat } from "./DaftarInvoiceKorporat.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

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
const ID_BARU = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2f";
const NOMOR = "IV-261206-7K3QXP";

const invoice = (o: Partial<InvoiceKorporat> = {}): InvoiceKorporat => ({
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  corporate_client_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  company_legal_name: "PT Maju Bersama",
  corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  service_name: "Paket MCU dasar",
  status: "issued",
  issue_date: "2026-12-06",
  due_date: "2026-12-20",
  total_idr: 3_052_500,
  replaces_invoice_number: null,
  paid_idr: 0,
  pending_idr: 0,
  ...o,
});

const pengganti: HasilPengganti = {
  cancelled_invoice_id: ID,
  b2b_invoice_id: ID_BARU,
  invoice_number: "IV-261207-AAAAAA",
  status: "issued",
  issue_date: "2026-12-07",
  due_date: "2026-12-21",
  total_idr: 3_052_500,
};

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string) => Promise.resolve(galatInvoice(status, amplopGalat(kode)));
const halaman = (items: readonly InvoiceKorporat[], nextCursor: string | null = null) => ok({ items, hasMore: nextCursor !== null, nextCursor });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienInvoice>): KlienInvoice => ({ daftar: tidakDipakai, ganti: tidakDipakai, ...o });
function ada<T>(nilai: T | undefined): T {
  if (nilai === undefined) throw new Error("elemen tidak ada");
  return nilai;
}
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien invoice Keuangan", () => {
  test("status UP-80; hanya Terbit dan Lewat jatuh tempo yang dapat diganti; alasan = kode server", () => {
    expect(["issued", "paid", "overdue", "cancelled", "x"].map((s) => labelStatusInvoice(s).label)).toEqual([
      "Terbit",
      "Lunas",
      "Lewat jatuh tempo",
      "Dibatalkan",
      "Status belum diketahui",
    ]);
    expect(["issued", "overdue", "paid", "cancelled"].map(dapatDiganti)).toEqual([true, true, false, false]);
    expect(ALASAN_BATAL.map((a) => a.kode)).toEqual(["company_data_correction", "bank_account_change", "other"]);
  });

  test("daftar dan ganti lewat BFF dengan token CSRF dan kode alasan", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      const badan = r.method === "POST" ? await r.text() : "";
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"} ${badan}`.trim());
      return r.method === "POST" ? json(201, amplop(pengganti)) : json(200, amplopDaftar([invoice()], { has_more: false }));
    });
    const k = buatKlienInvoice("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar();
    expect(h.ok && h.data.items).toEqual([invoice()]);
    const g = await k.ganti(ID, "other");
    expect(g.ok && g.data.invoice_number).toBe("IV-261207-AAAAAA");
    expect(dipanggil).toEqual([
      "GET /bff/backoffice/v1/corporate-invoices?limit=20 csrf=c",
      `POST /bff/backoffice/v1/corporate-invoices/${ID}/replacement csrf=c {"reason_code":"other"}`,
    ]);
  });

  test("daftar dengan saringan status mengirim ?status (kartu Beranda Keuangan: overdue); nilai URL tak dikenal diabaikan", async () => {
    const url: string[] = [];
    const f = vi.fn((r: Request) => {
      url.push(new URL(r.url).search);
      return json(200, amplopDaftar([invoice()], { has_more: false }));
    });
    const k = buatKlienInvoice("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    await k.daftar(undefined, "overdue");
    await k.daftar("cur", "overdue");
    expect(url).toEqual(["?limit=20&status=overdue", "?limit=20&cursor=cur&status=overdue"]);
    expect(["overdue", "issued", "paid", "cancelled"].map(saringanStatusDariUrl)).toEqual(["overdue", "issued", "paid", "cancelled"]);
    expect([undefined, "", "OVERDUE", "semua", ["overdue", "paid"]].map(saringanStatusDariUrl)).toEqual([undefined, undefined, undefined, undefined, undefined]);
  });

  test("negatif: 3125, 3005, 403 punya teks sendiri; 3124 tidak lagi dari penggantian (KEPUTUSAN-1951); galat jaringan 503", async () => {
    expect(galatInvoice(409, amplopGalat(RC.invoicePerusahaanDihapus)).pesan).toBe(
      "Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku.",
    );
    expect(galatInvoice(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/sudah tidak dapat dibatalkan/);
    expect(galatInvoice(409, amplopGalat(RC.penagihanBelumAktif)).pesan).toBe("Permintaan gagal. Coba lagi.");
    expect(galatInvoice(403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Menu ini hanya untuk sub-peran Keuangan.");
    const k = buatKlienInvoice("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(await k.daftar()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("DaftarInvoiceKorporat", () => {
  test("?status=overdue: daftar dimuat dengan saringan, penanda saringan dan tautan kembali ke semua status", async () => {
    const daftar = vi.fn(() => Promise.resolve({ ok: true as const, data: { items: [invoice({ status: "overdue" })], hasMore: false, nextCursor: null } }));
    render(<DaftarInvoiceKorporat csrfToken="c" status="overdue" klien={klien({ daftar })} />);
    await screen.findByText(NOMOR);
    expect(daftar).toHaveBeenCalledWith(undefined, "overdue");
    const penanda = screen.getByRole("status");
    expect(penanda.textContent).toContain("Lewat jatuh tempo");
    expect(within(penanda).getByRole("link", { name: "Tampilkan semua status" }).getAttribute("href")).toBe("/invoice-korporat");
  });

  test("TD-596 negatif balapan: saringan status berganti saat daftar lama belum dijawab; jawaban lama yang terlambat tidak menimpa daftar baru", async () => {
    type Hasil = Awaited<ReturnType<KlienInvoice["daftar"]>>;
    const tunda: Record<string, (h: Hasil) => void> = {};
    const daftar = vi.fn(
      (_c?: string, status?: string) =>
        new Promise<Hasil>((selesai) => {
          tunda[status ?? "semua"] = selesai;
        }),
    );
    const k = klien({ daftar });
    const { rerender } = render(<DaftarInvoiceKorporat csrfToken="c" klien={k} />);
    rerender(<DaftarInvoiceKorporat csrfToken="c" status="overdue" klien={k} />);
    await waitFor(() => {
      expect(daftar).toHaveBeenCalledTimes(2);
    });
    // Jawaban saringan baru tiba dulu, lalu jawaban saringan lama (semua status) yang terlambat.
    ada(tunda["overdue"])({ ok: true, data: { items: [invoice({ status: "overdue" })], hasMore: false, nextCursor: null } });
    expect(await screen.findByText(NOMOR)).toBeTruthy();
    ada(tunda["semua"])({ ok: true, data: { items: [invoice({ b2b_invoice_id: ID_BARU, invoice_number: "IV-261201-LAMA00" })], hasMore: true, nextCursor: "c2" } });
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryByText("IV-261201-LAMA00")).toBeNull();
    expect(screen.getByText(NOMOR)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  test("TD-596: saringan berganti mengosongkan daftar lama selama memuat (tidak tampil di bawah label saringan baru)", async () => {
    let selesaiBaru: ((h: Awaited<ReturnType<KlienInvoice["daftar"]>>) => void) | undefined;
    const daftar = vi.fn((_c?: string, status?: string) =>
      status === undefined ? halaman([invoice()]) : new Promise<Awaited<ReturnType<KlienInvoice["daftar"]>>>((r) => { selesaiBaru = r; }),
    );
    const k = klien({ daftar });
    const { rerender } = render(<DaftarInvoiceKorporat csrfToken="c" klien={k} />);
    await screen.findByText(NOMOR);
    rerender(<DaftarInvoiceKorporat csrfToken="c" status="paid" klien={k} />);
    await waitFor(() => {
      expect(screen.queryByText(NOMOR)).toBeNull();
    });
    expect(screen.getByLabelText("Memuat invoice")).toBeTruthy();
    ada(selesaiBaru)({ ok: true, data: { items: [], hasMore: false, nextCursor: null } });
  });

  test("tanpa saringan: tidak ada penanda saringan", async () => {
    render(<DaftarInvoiceKorporat csrfToken="c" klien={klien({ daftar: () => Promise.resolve({ ok: true as const, data: { items: [invoice()], hasMore: false, nextCursor: null } }) })} />);
    await screen.findByText(NOMOR);
    expect(screen.queryByRole("status")).toBeNull();
  });

  test("daftar: nomor, perusahaan, paket, tanggal, total, status (termasuk Lewat jatuh tempo); aksi hanya untuk yang dapat diganti", async () => {
    const { container } = render(
      <DaftarInvoiceKorporat
        csrfToken="c"
        klien={klien({
          daftar: () =>
            halaman([invoice({ status: "overdue" }), invoice({ b2b_invoice_id: ID_BARU, invoice_number: "IV-261201-BBBBBB", status: "cancelled" })]),
        })}
      />,
    );
    const tabel = await screen.findByRole("table");
    const baris = within(tabel).getAllByRole("row");
    expect(baris[1]?.textContent).toContain("Lewat jatuh tempo");
    expect(baris[1]?.textContent).toContain("PT Maju Bersama");
    expect(baris[1]?.textContent).toContain("Rp3.052.500");
    expect(within(ada(baris[1])).getByRole("button", { name: `Batalkan dan ganti invoice ${NOMOR}` })).toBeTruthy();
    expect(within(ada(baris[2])).queryByRole("button")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("batalkan + ganti: alasan wajib dipilih, satu permintaan dengan kode alasan, daftar dimuat ulang dan pengganti diumumkan", async () => {
    const daftar = vi
      .fn()
      .mockReturnValueOnce(halaman([invoice()]))
      .mockReturnValueOnce(
        halaman([
          invoice({ b2b_invoice_id: ID_BARU, invoice_number: pengganti.invoice_number, replaces_invoice_number: NOMOR }),
          invoice({ status: "cancelled" }),
        ]),
      );
    const ganti = vi.fn(() => ok(pengganti));
    render(<DaftarInvoiceKorporat csrfToken="c" klien={klien({ daftar, ganti })} />);
    fireEvent.click(await screen.findByRole("button", { name: `Batalkan dan ganti invoice ${NOMOR}` }));
    const kirim = screen.getByRole("button", { name: "Batalkan dan terbitkan pengganti" });
    fireEvent.click(kirim);
    expect(await screen.findByText("Pilih alasan pembatalan.")).toBeTruthy();
    expect(ganti).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Alasan pembatalan"), { target: { value: "company_data_correction" } });
    fireEvent.click(kirim);
    expect(await screen.findByText(/Invoice pengganti IV-261207-AAAAAA terbit/)).toBeTruthy();
    expect(ganti).toHaveBeenCalledTimes(1);
    expect(ganti).toHaveBeenCalledWith(ID, "company_data_correction");
    await waitFor(() => {
      expect(daftar).toHaveBeenCalledTimes(2);
    });
    expect(await screen.findByText(`(pengganti ${NOMOR})`)).toBeTruthy();
  });

  test("negatif: perusahaan terhapus (3125) tampil di panel, invoice lama tetap di daftar, panel tidak tertutup", async () => {
    const daftar = vi.fn(() => halaman([invoice()]));
    render(<DaftarInvoiceKorporat csrfToken="c" klien={klien({ daftar, ganti: () => gagal(409, RC.invoicePerusahaanDihapus) })} />);
    fireEvent.click(await screen.findByRole("button", { name: `Batalkan dan ganti invoice ${NOMOR}` }));
    fireEvent.change(screen.getByLabelText("Alasan pembatalan"), { target: { value: "other" } });
    fireEvent.click(screen.getByRole("button", { name: "Batalkan dan terbitkan pengganti" }));
    expect(await screen.findByText(/Invoice lama tetap berlaku/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Batalkan dan terbitkan pengganti" })).toBeTruthy();
    expect(daftar).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("button", { name: "Batalkan dan terbitkan pengganti" })).toBeNull();
  });

  test("negatif: sub-peran selain Keuangan (403) melihat galat, tanpa tabel", async () => {
    render(<DaftarInvoiceKorporat csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

// trace: TD-1501 (tabel invoice korporat di ponsel 390 px, varian aksi-bawah)
describe("tabel invoice korporat di ponsel", () => {
  test("Nomor invoice, Status, dan Aksi tetap; perusahaan, paket, tanggal, total, dan dibayar berlabel; aksi hanya satu kali dan sel aksi kosong tersembunyi", async () => {
    render(
      <DaftarInvoiceKorporat
        csrfToken="c"
        klien={klien({
          daftar: () =>
            halaman([invoice({ status: "overdue" }), invoice({ b2b_invoice_id: ID_BARU, invoice_number: "IV-261201-BBBBBB", status: "cancelled", paid_idr: 1_000_000, pending_idr: 500_000 })]),
        })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: "Invoice B2B semua perusahaan" });
    periksaTabelRingkas(tabel, {
      tetap: ["Nomor invoice", "Status", "Aksi"],
      sembunyi: ["Perusahaan", "Paket", "Terbit", "Jatuh tempo", "Total", "Dibayar"],
      label: ["Perusahaan", "Paket", "Terbit", "Jatuh tempo", "Total", "Dibayar"],
      aksiBawah: true,
    });
    const [pertama, kedua] = [...tabel.querySelectorAll("tbody tr")];
    expect(within(ada(pertama as HTMLElement)).getAllByRole("button", { name: `Batalkan dan ganti invoice ${NOMOR}` })).toHaveLength(1);
    // Sel aksi tanpa tindakan ("-") ikut disembunyikan di ponsel; sel aksi dengan tombol tetap terlihat.
    expect(pertama?.querySelector(".rs-sel-aksi")?.classList.contains("rs-kol-lebar")).toBe(false);
    expect(kedua?.querySelector(".rs-sel-aksi")?.classList.contains("rs-kol-lebar")).toBe(true);
    expect(kedua?.querySelector(".rs-ringkas-ponsel")?.textContent).toMatch(/DibayarRp1\.000\.000 \(menunggu: Rp500\.000\)/);
  });
});
