// TD-1700: tabel temuan rekonsiliasi (tabel padat) di ponsel 390 px. Berkas terpisah dari rekonsiliasi.test.tsx supaya
// tidak bertabrakan dengan perubahan tabel daftar rekonsiliasi (TD-1540/TD-1542). Aturan CSS dibuktikan E2E.
import { cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { DetailRekonsiliasi as Detail, ItemRekonsiliasi, KlienRekonsiliasi } from "../../lib/rekonsiliasi/klien.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { DetailRekonsiliasi } from "./DetailRekonsiliasi.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/rekonsiliasi-pembayaran", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const item = (o: Partial<ItemRekonsiliasi> = {}): ItemRekonsiliasi => ({
  b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a30",
  b2b_invoice_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31",
  invoice_number: "IV-270105-7K3QXP",
  company_legal_name: "PT Contoh Sejahtera",
  gateway_order_ref: "KP-270105-5M8RTQ",
  method_code: "QRIS",
  method_name: "QRIS",
  amount_idr: 1_221_000,
  check_kind: "status_check",
  attempt_status: "instruction_issued",
  gateway_status: "paid",
  gateway_amount_idr: 1_221_000,
  finding: "settled_without_notification",
  severity: "high",
  locked_fee_idr: null,
  actual_fee_idr: null,
  fee_difference_idr: null,
  ...o,
});

const biaya = item({
  b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40",
  invoice_number: "IV-270105-AAAAAA",
  check_kind: "capture",
  attempt_status: "captured",
  gateway_status: null,
  gateway_amount_idr: null,
  finding: "fee_difference",
  severity: "warning",
  locked_fee_idr: 8_547,
  actual_fee_idr: 8_987,
  fee_difference_idr: 440,
});

const detail = (items: readonly ItemRekonsiliasi[]): Detail => ({
  run: {
    reconciliation_run_id: ID,
    trigger_kind: "scheduled",
    business_date: "2027-01-05",
    period_start: "2027-01-04T17:00:00Z",
    period_end: "2027-01-05T17:00:00Z",
    started_at: "2027-01-05T17:09:58Z",
    finished_at: "2027-01-05T17:10:00Z",
    gateway_provider: "doku_simulation",
    checked_attempt_count: 2,
    checked_capture_count: 1,
    warning_count: 1,
    high_count: 1,
    truncated: false,
    journal_matching_available: false,
    split_report_available: false,
  },
  items: [...items],
});

const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (d: Detail): KlienRekonsiliasi => ({ daftar: tidakDipakai, jalankan: tidakDipakai, detail: () => Promise.resolve({ ok: true as const, data: d }) });

// trace: TD-1700 (tabel temuan rekonsiliasi di ponsel 390 px, tabel padat)
describe("tabel temuan rekonsiliasi di ponsel", () => {
  test("Tingkat dan invoice tetap; temuan, status, nominal, dan biaya berlabel di bawah invoice", async () => {
    const { container } = render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien(detail([item({ gateway_amount_idr: 1_200_000 }), biaya]))} />);
    const cek = await screen.findByRole("table", { name: "Cek status percobaan pembayaran" });
    periksaTabelRingkas(cek, {
      tetap: ["Tingkat", "Invoice dan perusahaan"],
      sembunyi: ["Temuan", "Status di aplikasi", "Status payment gateway", "Nominal"],
      label: ["Temuan", "Status di aplikasi", "Status payment gateway", "Nominal"],
    });
    const ringkasCek = cek.querySelector(".rs-ringkas-ponsel")?.textContent ?? "";
    expect(ringkasCek).toContain("TemuanDana tanpa notifikasi, invoice dilunasi. Dana ditemukan");
    expect(ringkasCek).toContain("Status di aplikasiMenunggu pembayaran");
    expect(ringkasCek).toContain("NominalRp1.221.000 (dibayar Rp1.200.000)");
    const tabelBiaya = screen.getByRole("table", { name: "Biaya payment gateway per pelunasan" });
    periksaTabelRingkas(tabelBiaya, {
      tetap: ["Tingkat", "Invoice dan perusahaan"],
      sembunyi: ["Temuan", "Tarif terkunci", "Biaya aktual", "Selisih"],
      label: ["Temuan", "Tarif terkunci", "Biaya aktual", "Selisih"],
    });
    expect(tabelBiaya.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("Tarif terkunciRp8.547Biaya aktualRp8.987Selisih+Rp440");
    // Lencana tingkat tetap di kolom sendiri (tidak disembunyikan) supaya temuan tinggi terlihat sekilas.
    expect(cek.querySelector("tbody tr > .rs-sel-tingkat .rs-badge")?.textContent).toContain("Tinggi");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("negatif: nominal payment gateway sama tidak menambah keterangan dibayar; biaya aktual kosong = Belum tersedia", async () => {
    render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien(detail([item(), { ...biaya, actual_fee_idr: null, fee_difference_idr: null }]))} />);
    const cek = await screen.findByRole("table", { name: "Cek status percobaan pembayaran" });
    expect(cek.querySelector(".rs-ringkas-ponsel")?.textContent).not.toContain("dibayar");
    const tabelBiaya = screen.getByRole("table", { name: "Biaya payment gateway per pelunasan" });
    expect(tabelBiaya.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("Biaya aktualBelum tersediaSelisih-");
  });
});
