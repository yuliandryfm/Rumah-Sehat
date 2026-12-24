import { cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test } from "vitest";
import type { KlienFaktur } from "../../lib/invoice/faktur.ts";
import type { DetailInvoice, KlienMutasi } from "../../lib/mutasi/klien.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { DetailInvoiceKorporat } from "./DetailInvoiceKorporat.tsx";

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
const NOMOR = "IV-261221-7K3QXP";

const detail = (o: Partial<DetailInvoice> = {}): DetailInvoice => ({
  b2b_invoice_id: ID,
  invoice_number: NOMOR,
  corporate_client_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  company_legal_name: "PT Maju Bersama",
  corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  service_name: "Paket MCU dasar",
  issue_date: "2026-12-21",
  due_date: "2027-01-04",
  total_idr: 3_052_500,
  issuer_legal_name: "PT Klinik Sehat Sentosa",
  destination_bank_name: null,
  destination_account_last4: null,
  status: "issued",
  order_status: "awaiting_payment",
  paid_idr: 0,
  pending_idr: 0,
  outstanding_idr: 3_052_500,
  payment_progress: "unpaid",
  allocations: [],
  tax_invoice_refs: [],
  ...o,
});

const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (d: DetailInvoice): KlienMutasi => ({
  pengaturan: tidakDipakai,
  ringkasan: tidakDipakai,
  daftar: tidakDipakai,
  detail: tidakDipakai,
  catat: tidakDipakai,
  bukaBukti: tidakDipakai,
  putuskanMutasi: tidakDipakai,
  balikMutasi: tidakDipakai,
  invoiceTerbuka: tidakDipakai,
  alokasikan: tidakDipakai,
  putuskanAlokasi: tidakDipakai,
  balikAlokasi: tidakDipakai,
  persetujuan: tidakDipakai,
  invoice: () => Promise.resolve({ ok: true as const, data: d }),
});
const klienFaktur: KlienFaktur = { catat: tidakDipakai, balik: tidakDipakai };

function teksDaftar(): string {
  const dl = document.querySelector(".bo-dl");
  if (dl === null) throw new Error("daftar pesanan tidak ada");
  return dl.textContent;
}

describe("DetailInvoiceKorporat (TD-870)", () => {
  test("invoice atas nama klinik: penerbit tampil, tanpa rekening tujuan dan berita transfer kosong", async () => {
    const { container } = render(<DetailInvoiceKorporat csrfToken="c" invoiceId={ID} klien={klien(detail())} klienFaktur={klienFaktur} />);
    await screen.findByRole("heading", { name: NOMOR, level: 1 });
    const teks = teksDaftar();
    expect(teks).toContain("Penerbit");
    expect(teks).toContain("PT Klinik Sehat Sentosa");
    expect(teks).not.toContain("Rekening tujuan");
    expect(teks).not.toContain("Berita transfer");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("invoice lama transfer manual: rekening tujuan bertanda invoice lama dengan 4 digit terakhir, tanpa penerbit", async () => {
    render(
      <DetailInvoiceKorporat
        csrfToken="c"
        invoiceId={ID}
        klien={klien(detail({ issuer_legal_name: null, destination_bank_name: "Bank Contoh", destination_account_last4: "2345" }))}
        klienFaktur={klienFaktur}
      />,
    );
    await screen.findByRole("heading", { name: NOMOR, level: 1 });
    const teks = teksDaftar();
    expect(teks).not.toContain("Penerbit");
    expect(teks).toContain("Rekening tujuan (invoice lama)");
    expect(teks).toContain("Bank Contoh •••• 2345");
    expect(teks).toContain(`Berita transfer${NOMOR}`);
  });
});

// trace: TD-1700 (tabel detail Back Office di ponsel 390 px)
describe("pembayaran invoice di ponsel", () => {
  test("Mutasi dan Status tetap; nominal berlabel di bawah referensi bank", async () => {
    const alokasi = {
      b2b_payment_allocation_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3e",
      b2b_invoice_id: ID,
      bank_statement_entry_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3f",
      bank_reference: "MLN0712-91388",
      value_date: "2026-12-22",
      payer_name: "PT MAJU BERSAMA",
      invoice_number: NOMOR,
      corporate_client_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
      company_legal_name: "PT Maju Bersama",
      amount_idr: 3_052_500,
      status: "effective" as const,
      version: 2,
      cross_company_acknowledged: false,
      recorded_by_me: false,
      last_step_by_me: false,
      last_reason_code: null,
      invoice_status: "paid" as const,
      recorded_at: "2026-12-22T03:30:00Z",
    };
    const { container } = render(
      <DetailInvoiceKorporat csrfToken="c" invoiceId={ID} klien={klien(detail({ status: "paid", paid_idr: 3_052_500, outstanding_idr: 0, payment_progress: "settled", allocations: [alokasi] }))} klienFaktur={klienFaktur} />,
    );
    const tabel = await screen.findByRole("table", { name: "Pembayaran invoice" });
    periksaTabelRingkas(tabel, { tetap: ["Mutasi", "Status"], sembunyi: ["Nominal"], label: ["Nominal"] });
    expect(tabel.querySelector(".rs-ringkas-ponsel")?.textContent).toBe("NominalRp3.052.500");
    expect(tabel.querySelector("tbody tr > :last-child")?.classList.contains("rs-sel-status")).toBe(true);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
