import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import type { DetailPesanan, KlienPesanan } from "../../lib/pesanan/klien.ts";
import {
  buatKlienTagihan,
  namaBerkasDari,
  type BerkasInvoice,
  type DetailInvoice,
  type HalamanApi,
  type KlienTagihan,
  type MetodeBayar,
  type PilihanBayar,
  type RingkasanInvoice,
  type SimulasiBayar,
} from "../../lib/tagihan/klien.ts";
import {
  TEKS_BUKAN_FAKTUR_PAJAK,
  TEKS_LEWAT_JATUH_TEMPO,
  TEKS_PERAN_RUANG_SEHAT,
  TEKS_PESANAN_DIBUAT,
  referensiBayarSah,
  ruteInvoice,
  rujukanSah,
} from "../../lib/tagihan/model.ts";
import { PesananDibuat } from "../pesanan/PesananDibuat.tsx";
import { DaftarTagihan } from "./DaftarTagihan.tsx";
import { DetailTagihan } from "./DetailTagihan.tsx";
import { SimulasiPembayaran } from "./SimulasiPembayaran.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_LAMA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a20";
const PESANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const NOMOR = "IV-261206-7K3QXP";
const KLINIK = "PT Klinik Sehat Sintetis";

const ringkasan = (o: Partial<RingkasanInvoice> = {}): RingkasanInvoice => ({
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  corporate_order_id: PESANAN,
  service_name: "Paket MCU dasar",
  status: "issued",
  issue_date: "2026-12-06",
  due_date: "2026-12-20",
  total_idr: 3_052_500,
  replaces_invoice_number: null,
  ...o,
});

const detail = (o: Partial<DetailInvoice> = {}): DetailInvoice => ({
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  corporate_order_id: PESANAN,
  status: "issued",
  issued_at: "2026-12-06T03:00:00Z",
  issue_date: "2026-12-06",
  payment_term_days: 14,
  due_date: "2026-12-20",
  company: { legal_name: "PT Maju Bersama", npwp: "01.234.567.8-901.000", office_address: "Jl. Sudirman No. 1, Jakarta" },
  lines: [{ line_no: 1, description: "Paket MCU dasar", quantity: 25, unit_price_idr: 110_000, amount_idr: 2_750_000 }],
  subtotal_idr: 2_750_000,
  tax_treatment: "taxable",
  tax_rate_bp: 1_100,
  tax_idr: 302_500,
  total_idr: 3_052_500,
  issuer: { legal_name: KLINIK, address: "Jl. Uji Sintetis No. 2, Jakarta Selatan, DKI Jakarta", npwp: "0000000000000016" },
  breakdown: {
    partner_unit_price_idr: 100_000,
    billed_participants: 25,
    partner_amount_idr: 2_500_000,
    platform_fee_unit_idr: 10_000,
    platform_fee_amount_idr: 250_000,
    partner_tax: { status: "charged", tax_idr: 275_000 },
    platform_tax: { status: "charged", tax_idr: 27_500 },
  },
  replaces: null,
  replaced_by: null,
  tax_invoice: null,
  ...o,
});

const halaman = (items: readonly RingkasanInvoice[], nextCursor: string | null = null): HalamanApi<RingkasanInvoice> => ({
  items,
  hasMore: nextCursor !== null,
  nextCursor,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string) => Promise.resolve(galat(status, amplopGalat(kode)));
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const pilihanKosong = (o: Partial<PilihanBayar> = {}): PilihanBayar => ({
  b2b_invoice_id: ID,
  invoice_amount_idr: 3_052_500,
  payable: true,
  methods: [],
  attempt: null,
  ...o,
});
const klien = (o: Partial<KlienTagihan>): KlienTagihan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  unduh: tidakDipakai,
  pilihanBayar: () => ok(pilihanKosong()),
  bayar: tidakDipakai,
  lanjutkan: tidakDipakai,
  simulasi: tidakDipakai,
  hasilSimulasi: tidakDipakai,
  ...o,
});

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien tagihan", () => {
  test("rujukan hanya UUID atau nomor IV-YYMMDD-XXXXXX huruf besar; rute di-encode", () => {
    expect(rujukanSah(ID)).toBe(true);
    expect(rujukanSah(NOMOR)).toBe(true);
    for (const salah of [NOMOR.toLowerCase(), "IV-261206-7K3QXI", "../pesanan", "", `${NOMOR}/document`, "IV-2612-ABCDEF"]) {
      expect(rujukanSah(salah), salah).toBe(false);
    }
    expect(ruteInvoice(NOMOR)).toBe(`/tagihan/${NOMOR}`);
    expect(ruteInvoice("a/../b")).toBe("/tagihan/a%2F..%2Fb");
  });

  test("teks invoice atas nama klinik sama dengan PDF; arahan lewat jatuh tempo tanpa kontak yang dikarang", () => {
    expect(TEKS_BUKAN_FAKTUR_PAJAK).toBe("Dokumen ini bukan Faktur Pajak.");
    expect(TEKS_PERAN_RUANG_SEHAT).toBe("Ruang Sehat bertindak sebagai platform dan penagih lewat payment gateway.");
    expect(TEKS_LEWAT_JATUH_TEMPO.isi).toContain("Layanan Pelanggan Ruang Sehat");
    expect(TEKS_LEWAT_JATUH_TEMPO.isi).not.toMatch(/[0-9]|@|rekening|transfer/i);
  });

  test("nama berkas hanya dari Content-Disposition yang aman; selain itu nama bawaan", () => {
    expect(namaBerkasDari(`attachment; filename="invoice-${NOMOR}.pdf"`, "x.pdf")).toBe(`invoice-${NOMOR}.pdf`);
    expect(namaBerkasDari('attachment; filename="../../etc/passwd"', "x.pdf")).toBe("x.pdf");
    expect(namaBerkasDari(null, "x.pdf")).toBe("x.pdf");
  });

  test("daftar, detail, dan unduh lewat BFF dengan token CSRF; unduhan mengembalikan PDF dan nama berkas", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      if (u.pathname.endsWith("/document")) {
        return Promise.resolve(
          new Response(new Uint8Array([0x25, 0x50, 0x44, 0x46]), {
            status: 200,
            headers: { "content-type": "application/pdf", "content-disposition": `attachment; filename="invoice-${NOMOR}.pdf"` },
          }),
        );
      }
      if (u.pathname.endsWith("/invoices")) return json(200, amplopDaftar([ringkasan()], { has_more: true, next_cursor: "k2" }));
      return json(200, amplop(detail()));
    });
    const k = buatKlienTagihan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar();
    expect(h.ok && h.data).toEqual({ items: [ringkasan()], hasMore: true, nextCursor: "k2" });
    await k.daftar("k2");
    const d = await k.detail(NOMOR);
    expect(d.ok && d.data.invoice_number).toBe(NOMOR);
    const u = await k.unduh(ID);
    expect(u.ok && u.data.namaBerkas).toBe(`invoice-${NOMOR}.pdf`);
    expect(u.ok && (await u.data.isi.arrayBuffer()).byteLength).toBe(4);
    expect(dipanggil).toEqual([
      "GET /bff/v1/corporate/invoices?limit=20 csrf=c",
      "GET /bff/v1/corporate/invoices?limit=20&cursor=k2 csrf=c",
      `GET /bff/v1/corporate/invoices/${NOMOR} csrf=c`,
      `GET /bff/v1/corporate/invoices/${ID}/document csrf=c`,
    ]);
  });

  test("negatif: unduhan 404, 403, bukan PDF, dan galat jaringan menjadi galat terkendali tanpa berkas", async () => {
    const opsi = (f: () => Promise<Response>) => ({ fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(
      await buatKlienTagihan(
        "c",
        opsi(() => json(404, amplopGalat(RC.tidakDitemukan))),
      ).unduh(ID),
    ).toMatchObject({
      ok: false,
      status: 404,
      kode: RC.tidakDitemukan,
    });
    expect(
      await buatKlienTagihan(
        "c",
        opsi(() => json(403, amplopGalat(RC.tidakDiizinkan))),
      ).unduh(ID),
    ).toMatchObject({ ok: false, status: 403 });
    expect(
      await buatKlienTagihan(
        "c",
        opsi(() => Promise.resolve(new Response("<html>", { status: 200, headers: { "content-type": "text/html" } }))),
      ).unduh(ID),
    ).toMatchObject({ ok: false, status: 502 });
    expect(
      await buatKlienTagihan(
        "c",
        opsi(() => Promise.reject(new Error("x"))),
      ).unduh(ID),
    ).toMatchObject({ ok: false, status: 503 });
    expect(
      await buatKlienTagihan(
        "c",
        opsi(() => json(404, amplopGalat(RC.tidakDitemukan))),
      ).detail(NOMOR),
    ).toMatchObject({ ok: false, status: 404 });
  });
});

describe("DaftarTagihan", () => {
  test("nomor, paket, tanggal, jatuh tempo, total, dan status bersimbol termasuk Lewat jatuh tempo dan rujukan pengganti", async () => {
    const { container } = render(
      <DaftarTagihan
        csrfToken="c"
        klien={klien({
          daftar: () =>
            ok(
              halaman([
                ringkasan({ status: "overdue" }),
                ringkasan({ b2b_invoice_id: ID_LAMA, invoice_number: "IV-261207-AAAAAA", replaces_invoice_number: NOMOR }),
              ]),
            ),
        })}
      />,
      dalamMain,
    );
    const tabel = await screen.findByRole("table");
    const baris = within(tabel).getAllByRole("row");
    expect(baris).toHaveLength(3);
    const pertama = baris[1];
    expect(pertama?.textContent).toContain("Lewat jatuh tempo");
    expect(pertama?.textContent).toContain("6 Desember 2026");
    expect(pertama?.textContent).toContain("20 Desember 2026");
    expect(pertama?.textContent).toContain("Rp3.052.500");
    expect(within(tabel).getByRole("link", { name: NOMOR }).getAttribute("href")).toBe(`/tagihan/${ID}`);
    expect(baris[2]?.textContent).toContain(`Pengganti ${NOMOR}`);
    expect(baris[2]?.textContent).not.toContain("(pengganti");
    expect(within(tabel).getByRole("link", { name: NOMOR }).hasAttribute("data-row-link")).toBe(true);
    expect(pertama?.className).toContain("rs-dt__baris-klik");
    expect(within(tabel).getByRole("columnheader", { name: "Buka detail" })).toBeDefined();
    expect(screen.getByText("Invoice perusahaan dan status pembayarannya.")).toBeDefined();
    expect(baris[2]?.textContent).toContain("Terbit");
    // Ponsel (<600 px, CSS): hanya Nomor invoice dan panah; paket, jatuh tempo, total, dan status berlabel di bawah nomor.
    expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
    const kepala = within(tabel).getAllByRole("columnheader");
    expect(kepala.filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Nomor invoice", "Buka detail"]);
    const ringkas = [...(pertama?.querySelectorAll(".rs-ringkas-ponsel > div") ?? [])].map((d) => d.querySelector("dt")?.textContent);
    expect(ringkas).toEqual(["Paket", "Jatuh tempo", "Total", "Status"]);
    expect(pertama?.querySelector(".rs-ringkas-ponsel")?.textContent).toMatch(/20 Desember 2026.*Rp3\.052\.500.*Lewat jatuh tempo/);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("kosong: 'Belum ada invoice'; muat lebih banyak memakai cursor", async () => {
    render(<DaftarTagihan csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />, dalamMain);
    expect(await screen.findByRole("heading", { name: "Belum ada invoice" })).toBeTruthy();
    cleanup();
    const daftar = vi
      .fn()
      .mockReturnValueOnce(ok(halaman([ringkasan()], "k2")))
      .mockReturnValueOnce(ok(halaman([ringkasan({ b2b_invoice_id: ID_LAMA, invoice_number: "IV-261201-BBBBBB" })])));
    render(<DaftarTagihan csrfToken="c" klien={klien({ daftar })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("IV-261201-BBBBBB")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith("k2");
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  test("negatif: perusahaan belum Aktif (403) tampil sebagai layar akses, tanpa tabel", async () => {
    render(<DaftarTagihan csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("DetailTagihan", () => {
  // trace: US-1909 AC1, AC7 (CR-057 Paket 4A: atas nama klinik, harga klinik + biaya platform, PPN per pihak, tanpa rekening)
  test("semua isian US-1909 AC1: penerbit klinik, perusahaan, rincian klinik dan biaya platform, PPN per pihak, total, bukan Faktur Pajak", async () => {
    const { container } = render(<DetailTagihan csrfToken="c" rujukan={NOMOR} klien={klien({ detail: () => ok(detail()) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: `Invoice ${NOMOR}` })).toBeTruthy();
    const teks = document.body.textContent;
    for (const s of [
      "Terbit",
      "6 Desember 2026",
      "20 Desember 2026 (14 hari kalender)",
      "PT Maju Bersama",
      "01.234.567.8-901.000",
      "Jl. Sudirman No. 1, Jakarta",
      "Harga layanan klinik: Paket MCU dasar",
      "25 orang × Rp100.000",
      "Rp2.500.000",
      "Biaya platform Ruang Sehat",
      "25 orang × Rp10.000",
      "Rp250.000",
      "Rp2.750.000",
      "PPN klinik (11%)",
      "Rp275.000",
      "PPN Ruang Sehat (11%)",
      "Rp27.500",
      "Rp3.052.500",
      TEKS_BUKAN_FAKTUR_PAJAK,
      TEKS_PERAN_RUANG_SEHAT,
      KLINIK,
      "Jl. Uji Sintetis No. 2, Jakarta Selatan, DKI Jakarta",
      "0000000000000016",
    ]) {
      expect(teks, s).toContain(s);
    }
    const penerbit = screen.getByRole("region", { name: "Diterbitkan oleh" });
    expect(within(penerbit).getByText(KLINIK)).toBeTruthy();
    const tabel = screen.getByRole("table", { name: /Rincian tagihan/ });
    expect(within(tabel).getAllByRole("row")).toHaveLength(7);
    expect(screen.getByRole("link", { name: "Lihat pesanan" }).getAttribute("href")).toBe(`/pesanan/${PESANAN}`);
    // Tanpa peserta, tanpa kata margin, tanpa status PKP atau alasan pajak, tanpa rekening tujuan (AB-87, B-1, AC7).
    expect(teks).not.toMatch(/margin|@|pkp|dibebaskan|rekening|bank/i);
    expect(screen.queryByText("Lewat jatuh tempo")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("PPN pihak yang tidak dikenakan berlabel netral; klinik tanpa NPWP tidak menampilkan baris NPWP penerbit", async () => {
    const d = detail({
      tax_idr: 27_500,
      total_idr: 2_777_500,
      issuer: { legal_name: KLINIK, address: "Jl. Uji Sintetis No. 2, Jakarta Selatan, DKI Jakarta", npwp: null },
    });
    const b = d.breakdown;
    if (b === null || b === undefined) throw new Error("fixture");
    const { container } = render(
      <DetailTagihan
        csrfToken="c"
        rujukan={ID}
        klien={klien({ detail: () => ok({ ...d, breakdown: { ...b, partner_tax: { status: "not_charged", tax_idr: 0 } } }) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("PPN klinik (tidak dikenakan)")).toBeTruthy();
    expect(screen.getByText("PPN Ruang Sehat (11%)")).toBeTruthy();
    const penerbit = screen.getByRole("region", { name: "Diterbitkan oleh" });
    expect(within(penerbit).queryByText("NPWP")).toBeNull();
    expect(document.body.textContent).not.toMatch(/pkp|dibebaskan|bebas ppn/i);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("invoice lama tanpa salinan penerbit: baris paket dan satu baris pajak, tanpa panel penerbit dan tanpa rekening", async () => {
    render(
      <DetailTagihan csrfToken="c" rujukan={ID} klien={klien({ detail: () => ok(detail({ issuer: null, breakdown: null })) })} />,
      dalamMain,
    );
    expect(await screen.findByText("Pajak PPN (11%)")).toBeTruthy();
    const teks = document.body.textContent;
    for (const s of ["Paket MCU dasar", "25 orang × Rp110.000", "Rp2.750.000", "Rp302.500", "Rp3.052.500", TEKS_BUKAN_FAKTUR_PAJAK]) {
      expect(teks, s).toContain(s);
    }
    expect(screen.queryByRole("region", { name: "Diterbitkan oleh" })).toBeNull();
    expect(teks).not.toMatch(/Biaya platform|rekening|bank/i);
  });

  test("US-1926 AC4: nomor dan tanggal faktur pajak klinik tampil bila sudah dicatat; tanpa nomor tidak ada barisnya", async () => {
    const { container } = render(
      <DetailTagihan
        csrfToken="c"
        rujukan={ID}
        klien={klien({ detail: () => ok(detail({ status: "paid", tax_invoice: { tax_invoice_number: "010.000-26.12345678", tax_invoice_date: "2026-12-15" } })) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("010.000-26.12345678")).toBeTruthy();
    const teks = document.body.textContent;
    expect(teks).toContain("Nomor faktur pajak klinik");
    expect(teks).toContain("15 Desember 2026");
    expect(await pelanggaranA11y(container)).toEqual([]);
    cleanup();
    render(<DetailTagihan csrfToken="c" rujukan={ID} klien={klien({ detail: () => ok(detail({ status: "paid" })) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: `Invoice ${NOMOR}` })).toBeTruthy();
    expect(document.body.textContent).not.toContain("Nomor faktur pajak klinik");
  });

  // trace: US-1909 AC9 (lewat jatuh tempo: tanpa tombol Bayar, diarahkan ke Layanan Pelanggan)
  test("Lewat jatuh tempo: tanpa tombol Bayar, arahan ke Layanan Pelanggan untuk invoice pengganti, tanpa sanksi yang dikarang (PT-63)", async () => {
    const pilihanBayar = vi.fn(() => ok(pilihanKosong({ payable: false, methods: [QRIS] })));
    const { container } = render(
      <DetailTagihan
        csrfToken="c"
        rujukan={ID}
        klien={klien({
          detail: () => ok(detail({ status: "overdue" })),
          pilihanBayar,
        })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Lewat jatuh tempo")).toBeTruthy();
    expect(screen.getByText(TEKS_LEWAT_JATUH_TEMPO.judul)).toBeTruthy();
    expect(pilihanBayar).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain(TEKS_LEWAT_JATUH_TEMPO.isi);
    expect(screen.queryByRole("heading", { name: "Pembayaran" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Bayar/ })).toBeNull();
    expect(document.body.textContent).not.toMatch(/denda|sanksi|dibatalkan otomatis/i);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("invoice Dibatalkan menaut ke penggantinya; pengganti menaut ke invoice yang digantikan", async () => {
    render(
      <DetailTagihan
        csrfToken="c"
        rujukan={ID_LAMA}
        klien={klien({ detail: () => ok(detail({ status: "cancelled", replaced_by: { b2b_invoice_id: ID, invoice_number: "IV-261207-CCCCCC" } })) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Invoice ini sudah dibatalkan")).toBeTruthy();
    expect(screen.getByRole("link", { name: "IV-261207-CCCCCC" }).getAttribute("href")).toBe(`/tagihan/${ID}`);
    cleanup();
    render(
      <DetailTagihan
        csrfToken="c"
        rujukan={ID}
        klien={klien({ detail: () => ok(detail({ replaces: { b2b_invoice_id: ID_LAMA, invoice_number: "IV-261201-DDDDDD" } })) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Menggantikan invoice")).toBeTruthy();
    expect(screen.getByRole("link", { name: "IV-261201-DDDDDD" }).getAttribute("href")).toBe(`/tagihan/${ID_LAMA}`);
  });

  // trace: US-1920 AC1, AC9 (invoice ikut Dibatalkan bersama pesanan, tanpa pengganti, tidak perlu dibayar)
  test("invoice Dibatalkan karena pesanannya dibatalkan: tidak perlu dibayar, menaut ke pesanan, tanpa rekening tujuan", async () => {
    const { container } = render(
      <DetailTagihan csrfToken="c" rujukan={ID} klien={klien({ detail: () => ok(detail({ status: "cancelled", replaced_by: null })) })} />,
      dalamMain,
    );
    expect(await screen.findByText("Invoice ini sudah dibatalkan")).toBeTruthy();
    expect(document.body.textContent).toContain("Invoice ini tidak perlu dibayar.");
    expect(screen.getByRole("link", { name: "pesanan" }).getAttribute("href")).toBe(`/pesanan/${PESANAN}`);
    expect(document.body.textContent).not.toMatch(/rekening|bank/i);
    expect(screen.queryByText(TEKS_LEWAT_JATUH_TEMPO.judul)).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("unduh: satu permintaan dengan ID invoice, berkas diserahkan untuk disimpan; galat unduh tampil tanpa berkas", async () => {
    const berkas: BerkasInvoice = { isi: new Blob(["%PDF"]), namaBerkas: `invoice-${NOMOR}.pdf` };
    const unduh = vi.fn().mockReturnValueOnce(ok(berkas)).mockReturnValueOnce(gagal(503, "9003"));
    const simpan = vi.fn();
    render(<DetailTagihan csrfToken="c" rujukan={NOMOR} simpan={simpan} klien={klien({ detail: () => ok(detail()), unduh })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Unduh invoice (PDF)" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith(berkas);
    });
    expect(unduh).toHaveBeenCalledWith(ID);
    fireEvent.click(screen.getByRole("button", { name: "Unduh invoice (PDF)" }));
    expect(await screen.findByText("Invoice tidak dapat diunduh")).toBeTruthy();
    expect(simpan).toHaveBeenCalledTimes(1);
  });

  test("negatif isolasi: invoice perusahaan lain (404) tampil 'Data tidak ditemukan' tanpa isi invoice dan tanpa tombol unduh", async () => {
    render(<DetailTagihan csrfToken="c" rujukan={NOMOR} klien={klien({ detail: () => gagal(404, RC.tidakDitemukan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Unduh/ })).toBeNull();
    expect(document.body.textContent).not.toContain(NOMOR);
  });
});

describe("PesananDibuat (KR-24)", () => {
  const pesanan = (o: Partial<DetailPesanan> = {}): DetailPesanan => ({
    corporate_order_id: PESANAN,
    order_number: "PK-261206-7K3QXP",
    catalog_item_id: ID,
    created_at: "2026-12-06T03:00:00Z",
    status: "awaiting_payment",
    service_name: "Paket MCU dasar",
    package_kind: "mass_mcu",
    partner_name: "Klinik Sehat Sentosa",
    location_kind: "partner_site",
    participant_count: 25,
    onsite_address: null,
    status_history: [{ status: "awaiting_payment", changed_at: "2026-12-06T03:00:00Z" }],
    schedule_changes: [],
    invoice: { b2b_invoice_id: ID, invoice_number: NOMOR, status: "issued", issue_date: "2026-12-06", due_date: "2026-12-20", total_idr: 3_052_500 },
    ...o,
  });
  const klienPesanan = (detail: KlienPesanan["detail"]): KlienPesanan => ({
    daftar: tidakDipakai,
    detail,
    ringkas: tidakDipakai,
    konfirmasi: tidakDipakai,
    pratinjau: tidakDipakai,
    peserta: tidakDipakai,
    batalkan: tidakDipakai,
    kirimUlangUndangan: tidakDipakai,
    kehadiran: tidakDipakai,
    unduhKehadiran: tidakDipakai,
    ringkasanHasil: tidakDipakai,
    ringkasanHasilPeserta: tidakDipakai,
    unduhRingkasanHasil: tidakDipakai,
  });

  test("status pesanan, invoice, langkah berikutnya, dan tombol Lihat invoice / Lihat peserta pesanan / Pesan lagi", async () => {
    const { container } = render(<PesananDibuat csrfToken="c" id={PESANAN} klien={klienPesanan(() => ok(pesanan()))} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: TEKS_PESANAN_DIBUAT.judul })).toBeTruthy();
    const teks = document.body.textContent;
    for (const s of ["Menunggu pembayaran", NOMOR, "Terbit", "20 Desember 2026", "Rp3.052.500", ...TEKS_PESANAN_DIBUAT.langkah]) {
      expect(teks, s).toContain(s);
    }
    // trace: TD-573 (nomor pesanan tampil saat pesanan dibuat)
    expect(screen.getByText("Nomor pesanan").nextElementSibling?.textContent).toBe("PK-261206-7K3QXP");
    expect(screen.getByRole("link", { name: "Lihat invoice" }).getAttribute("href")).toBe(`/tagihan/${ID}`);
    expect(screen.getByRole("link", { name: "Pesan lagi" }).getAttribute("href")).toBe("/katalog");
    // Peserta sudah dibekukan saat konfirmasi (CR-051 P4): "Unggah peserta" diganti tautan ke tab Peserta pesanan.
    expect(screen.getByRole("link", { name: "Lihat peserta pesanan" }).getAttribute("href")).toBe(`/pesanan/${PESANAN}/peserta`);
    expect(screen.queryByRole("button", { name: "Unggah peserta" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("negatif: pesanan perusahaan lain (404) tampil 'Data tidak ditemukan' tanpa data invoice", async () => {
    render(<PesananDibuat csrfToken="c" id={PESANAN} klien={klienPesanan(() => gagal(404, RC.tidakDitemukan))} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Lihat invoice" })).toBeNull();
  });
});

// Nilai biaya sintetis untuk test (bukan tarif sungguhan; tarif berasal dari server, Paket 1C).
const QRIS: MetodeBayar = {
  payment_method_fee_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31",
  method_code: "QRIS",
  display_name: "QRIS",
  fee_idr: 0,
  amount_idr: 3_052_500,
};
const VA: MetodeBayar = {
  payment_method_fee_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a32",
  method_code: "VIRTUAL_ACCOUNT_CONTOH",
  display_name: "Virtual Account Bank Contoh",
  fee_idr: 4_000,
  amount_idr: 3_056_500,
};

describe("pembayaran invoice lewat payment gateway (CR-057 Paket 3, US-1921)", () => {
  test("rincian biaya dari server; Bayar mengirim metode, tarif, dan kunci lalu membuka halaman pembayaran", async () => {
    const bayar = vi.fn<KlienTagihan["bayar"]>(() =>
      ok({
        attempt: {
          b2b_payment_attempt_id: ID_LAMA,
          method_code: "VIRTUAL_ACCOUNT_CONTOH",
          method_display_name: "Virtual Account Bank Contoh",
          invoice_amount_idr: 3_052_500,
          fee_idr: 4_000,
          amount_idr: 3_056_500,
          status: "instruction_issued" as const,
          created_at: "2026-12-10T03:00:00Z",
          expires_at: "2026-12-10T04:00:00Z",
        },
        redirect_url: "https://sandbox.doku.com/checkout-link-v2/uji",
      }),
    );
    const buka = vi.fn();
    const { container } = render(
      <DetailTagihan
        csrfToken="c"
        rujukan={NOMOR}
        bukaHalamanBayar={buka}
        buatKunci={() => "kunci-uji"}
        klien={klien({ detail: () => ok(detail()), pilihanBayar: () => ok(pilihanKosong({ methods: [QRIS, VA] })), bayar })}
      />,
      dalamMain,
    );
    const grup = await screen.findByRole("group", { name: "Metode pembayaran" });
    expect(within(grup).getByRole<HTMLInputElement>("radio", { name: "QRIS" }).checked).toBe(true);
    fireEvent.click(within(grup).getByRole("radio", { name: "Virtual Account Bank Contoh" }));
    const rincian = screen.getByLabelText("Rincian pembayaran");
    expect(rincian.textContent).toContain("4.000");
    expect(rincian.textContent).toContain("3.056.500");
    fireEvent.click(screen.getByRole("button", { name: /Bayar/ }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith("https://sandbox.doku.com/checkout-link-v2/uji");
    });
    expect(bayar).toHaveBeenCalledWith(ID, VA, "kunci-uji");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("biaya berubah (3155): pesan dari kode dan rincian dimuat ulang; timeout memakai kunci yang sama", async () => {
    let muat = 0;
    const pilihanBayar = vi.fn(() => {
      muat += 1;
      return ok(pilihanKosong({ methods: [QRIS] }));
    });
    const bayar = vi
      .fn<KlienTagihan["bayar"]>()
      .mockImplementationOnce(() => gagal(504, RC.gatewayTimeout))
      .mockImplementationOnce(() => gagal(409, RC.biayaMetodeBerubah));
    let n = 0;
    render(
      <DetailTagihan
        csrfToken="c"
        rujukan={NOMOR}
        bukaHalamanBayar={vi.fn()}
        buatKunci={() => `kunci-${String(++n)}`}
        klien={klien({ detail: () => ok(detail()), pilihanBayar, bayar })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Bayar/ }));
    expect(await screen.findByText(/tidak akan dibuat dua kali/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Bayar/ }));
    expect(await screen.findByText(/Biaya metode pembayaran berubah/)).toBeTruthy();
    expect(bayar.mock.calls.map((c) => c[2])).toEqual(["kunci-1", "kunci-1"]);
    await waitFor(() => {
      expect(muat).toBe(2);
    });
  });

  test("instruksi aktif: Lanjutkan pembayaran; tanpa metode: info tanpa angka tarif; invoice Dibatalkan: tanpa panel", async () => {
    const lanjutkan = vi.fn(() =>
      ok({
        attempt: {
          b2b_payment_attempt_id: ID_LAMA,
          method_code: "QRIS",
          method_display_name: "QRIS",
          invoice_amount_idr: 3_052_500,
          fee_idr: 0,
          amount_idr: 3_052_500,
          status: "instruction_issued" as const,
          created_at: "2026-12-10T03:00:00Z",
          expires_at: "2026-12-10T04:00:00Z",
        },
        redirect_url: "https://sandbox.doku.com/checkout-link-v2/aktif",
      }),
    );
    const buka = vi.fn();
    const aktif = pilihanKosong({
      methods: [QRIS],
      attempt: {
        b2b_payment_attempt_id: ID_LAMA,
        method_code: "QRIS",
        method_display_name: "QRIS",
        invoice_amount_idr: 3_052_500,
        fee_idr: 0,
        amount_idr: 3_052_500,
        status: "instruction_issued",
        created_at: "2026-12-10T03:00:00Z",
        expires_at: "2026-12-10T04:00:00Z",
      },
    });
    render(
      <DetailTagihan
        csrfToken="c"
        rujukan={NOMOR}
        bukaHalamanBayar={buka}
        klien={klien({ detail: () => ok(detail()), pilihanBayar: () => ok(aktif), lanjutkan })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Menunggu pembayaran")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan pembayaran" }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith("https://sandbox.doku.com/checkout-link-v2/aktif");
    });
    cleanup();
    render(<DetailTagihan csrfToken="c" rujukan={NOMOR} klien={klien({ detail: () => ok(detail()) })} />, dalamMain);
    expect(await screen.findByText("Pembayaran online belum tersedia")).toBeTruthy();
    // TD-800, KEPUTUSAN-1881: tanpa saran transfer manual (CR-057, ADR-036 butir 11).
    const belumTersedia = screen.getByText("Pembayaran online belum tersedia").closest(".rs-alert");
    expect(belumTersedia?.textContent).toMatch(/Layanan Pelanggan Ruang Sehat/);
    expect(belumTersedia?.textContent).not.toMatch(/transfer|rekening/i);
    cleanup();
    const pilihanBayar = vi.fn(() => ok(pilihanKosong()));
    render(
      <DetailTagihan csrfToken="c" rujukan={NOMOR} klien={klien({ detail: () => ok(detail({ status: "cancelled" })), pilihanBayar })} />,
      dalamMain,
    );
    expect(await screen.findByText("Invoice ini sudah dibatalkan")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Pembayaran" })).toBeNull();
    expect(pilihanBayar).not.toHaveBeenCalled();
  });
});

const REF = "KP-261210-7K3QXP";
const simulasi = (status: SimulasiBayar["attempt"]["status"]): SimulasiBayar => ({
  gateway_order_ref: REF,
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  method_display_name: "QRIS",
  attempt: {
    b2b_payment_attempt_id: ID_LAMA,
    method_code: "QRIS",
    method_display_name: "QRIS",
    invoice_amount_idr: 3_052_500,
    fee_idr: 0,
    amount_idr: 3_052_500,
    status,
    created_at: "2026-12-10T03:00:00Z",
    expires_at: "2026-12-10T04:00:00Z",
  },
});

describe("halaman bayar tiruan SIMULASI (KEPUTUSAN-1773)", () => {
  test("berlabel SIMULASI; pilihan hasil dikirim ke server lalu status terbaru ditampilkan", async () => {
    const hasilSimulasi = vi.fn<KlienTagihan["hasilSimulasi"]>(() => ok(simulasi("captured")));
    const { container } = render(
      <SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => ok(simulasi("instruction_issued")), hasilSimulasi })} />,
      dalamMain,
    );
    expect(await screen.findByText("SIMULASI: bukan halaman pembayaran sungguhan")).toBeTruthy();
    expect(screen.getByText("SIMULASI")).toBeTruthy();
    expect(screen.getAllByText("3.052.500", { exact: false }).length).toBeGreaterThan(0);
    expect(screen.getByText("KP-261210-7K3QXP")).toBeTruthy();
    const tombol = screen.getAllByRole("button").map((b) => b.textContent);
    expect(tombol).toEqual(["Simulasikan pembayaran berhasil", "Simulasikan pembayaran gagal", "Simulasikan batas waktu habis"]);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Simulasikan pembayaran berhasil" }));
    expect(await screen.findByText("Pembayaran simulasi diterima dan invoice berstatus Lunas.")).toBeTruthy();
    expect(hasilSimulasi).toHaveBeenCalledWith(REF, "paid");
    expect(screen.queryByRole("button", { name: /Simulasikan/ })).toBeNull();
  });

  test("hasil kedua (3005) tampil dari kode; mode simulasi mati (404) = Data tidak ditemukan", async () => {
    render(
      <SimulasiPembayaran
        csrfToken="c"
        referensi={REF}
        klien={klien({ simulasi: () => ok(simulasi("instruction_issued")), hasilSimulasi: () => gagal(409, RC.konflikStatus) })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Simulasikan pembayaran gagal" }));
    expect(await screen.findByText(/tidak lagi menunggu/)).toBeTruthy();
    cleanup();
    render(<SimulasiPembayaran csrfToken="c" referensi={REF} klien={klien({ simulasi: () => gagal(404, RC.tidakDitemukan) })} />, dalamMain);
    expect(await screen.findByText("Data tidak ditemukan")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Simulasikan/ })).toBeNull();
  });

  test("referensi pembayaran hanya bentuk KP-YYMMDD-XXXXXX", () => {
    expect(referensiBayarSah(REF)).toBe(true);
    for (const salah of ["", "KP-26121-7K3QXP", "KP-261210-7K3QXI", "kp-261210-7k3qxp", "KP-261210-7K3QXP/../x", NOMOR]) {
      expect(referensiBayarSah(salah)).toBe(false);
    }
  });
});
