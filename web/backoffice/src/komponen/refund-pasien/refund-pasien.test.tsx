import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienRefund, galatRefund, type DanaRefund, type KlienRefund } from "../../lib/refund-pasien/klien.ts";
import { infoKasus, labelJenisPesanan, labelMetode, labelStatusPesanan } from "../../lib/refund-pasien/model.ts";
import { AntreanRefund } from "./AntreanRefund.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/refund-pasien", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const dana = (o: Partial<DanaRefund> = {}): DanaRefund => ({
  payment_receipt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
  refund_case: "rf_14",
  recorded_at: "2027-03-01T03:00:05Z",
  received_at: "2027-03-01T03:00:00Z",
  amount_received_idr: 100000,
  expected_amount_idr: 110000,
  gateway_provider: "doku_simulation",
  gateway_order_ref: "PP-270301-4H8T2W",
  gateway_transaction_ref: "TRX-01",
  payment_method_code: "VIRTUAL_ACCOUNT_BCA",
  order: {
    order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a30",
    order_number: "RS-270301-7K2M9Q",
    order_kind: "clinic_registration",
    status: "expired",
    partner_name: "Klinik Sehat Sentosa",
  },
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien refund pasien", () => {
  test("kasus, jenis, status, dan metode dari kode; kode asing tidak ditebak", () => {
    expect(["rf_12", "rf_13", "rf_14", "rf_99"].map((k) => infoKasus(k).label)).toEqual([
      "Pembayaran ganda",
      "Dibayar setelah kedaluwarsa",
      "Nominal berbeda",
      "Kasus tidak dikenal",
    ]);
    expect(infoKasus("rf_14").rf).toBe("RF-14");
    expect(labelJenisPesanan("lab_registration")).toBe("Pendaftaran lab");
    expect(labelJenisPesanan("baru")).toBe("baru");
    expect(labelStatusPesanan("expired")).toBe("Kedaluwarsa");
    expect(labelStatusPesanan("x_baru")).toBe("x_baru");
    expect(["QRIS", "VIRTUAL_ACCOUNT_BANK_MANDIRI", "CREDIT_CARD", "LAIN"].map(labelMetode)).toEqual([
      "QRIS",
      "Virtual account BANK MANDIRI",
      "Kartu kredit",
      "LAIN",
    ]);
  });

  test("klien memanggil antrean lewat BFF dengan token CSRF, saringan, dan cursor; galat dari kode/status", async () => {
    const panggilan: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      panggilan.push(`${r.method} ${u.pathname}${u.search} ${r.headers.get("x-csrf-token") ?? ""}`);
      return json(200, amplopDaftar([dana()], { has_more: true, next_cursor: "c2" }));
    });
    const k = buatKlienRefund("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const a = await k.daftar(null, null);
    expect(a.ok && a.data.berikutnya).toBe("c2");
    expect(a.ok && a.data.item[0]?.gateway_order_ref).toBe("PP-270301-4H8T2W");
    await k.daftar("rf_13", "c2");
    expect(panggilan).toEqual([
      "GET /bff/backoffice/v1/patient-refund-queue?limit=20 c",
      "GET /bff/backoffice/v1/patient-refund-queue?limit=20&refund_case=rf_13&cursor=c2 c",
    ]);
    expect(galatRefund(403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Menu ini hanya untuk sub-peran Keuangan.");
    const putus = buatKlienRefund("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const p = await putus.daftar(null, null);
    expect(p.ok).toBe(false);
  });
});

describe("layar refund pasien manual", () => {
  test("tabel menampilkan kasus, pesanan, referensi pembayaran, nominal dikembalikan, tagihan bila berbeda, dan label SIMULASI", async () => {
    const daftar = vi.fn<KlienRefund["daftar"]>(() =>
      ok({ item: [dana(), dana({ payment_receipt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c", refund_case: "rf_12", amount_received_idr: 110000, gateway_provider: "doku", payment_method_code: "QRIS", gateway_transaction_ref: null })], berikutnya: null }),
    );
    const { container } = render(<AntreanRefund csrfToken="c" klien={{ daftar }} />);
    const tabel = await screen.findByRole("table");
    const baris = within(tabel).getAllByRole("row");
    expect(baris).toHaveLength(3);
    const [, satu, dua] = baris;
    if (satu === undefined || dua === undefined) throw new Error("baris tabel kurang");
    expect(within(satu).getByText("Nominal berbeda")).toBeTruthy();
    expect(within(satu).getByText("RS-270301-7K2M9Q")).toBeTruthy();
    expect(within(satu).getByText(/Pendaftaran klinik · Klinik Sehat Sentosa/)).toBeTruthy();
    expect(within(satu).getByText("Status pesanan: Kedaluwarsa")).toBeTruthy();
    expect(within(satu).getByText("PP-270301-4H8T2W")).toBeTruthy();
    expect(within(satu).getByText("SIMULASI")).toBeTruthy();
    expect(within(satu).getByText(/Virtual account BCA · ID transaksi TRX-01/)).toBeTruthy();
    expect(within(satu).getByText("Rp100.000")).toBeTruthy();
    expect(within(satu).getByText("Tagihan Rp110.000")).toBeTruthy();
    expect(within(dua).getByText("Pembayaran ganda")).toBeTruthy();
    expect(within(dua).queryByText(/Tagihan/)).toBeNull();
    expect(within(dua).queryByText("SIMULASI")).toBeNull();
    expect(screen.getByText("Mode simulasi")).toBeTruthy();
    expect(screen.getByText("Penyelesaian belum dicatat di halaman ini")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
    expect(daftar).toHaveBeenCalledWith(null, null);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("saringan kasus memuat ulang dari server; Muat lebih banyak menambah halaman berikutnya", async () => {
    const daftar = vi.fn((kasus: string | null, cursor: string | null) =>
      cursor === null
        ? ok({ item: [dana({ refund_case: (kasus ?? "rf_14") as DanaRefund["refund_case"] })], berikutnya: "c2" })
        : ok({ item: [dana({ payment_receipt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d", gateway_order_ref: "PP-270301-ZZZZZZ" })], berikutnya: null }),
    );
    render(<AntreanRefund csrfToken="c" klien={{ daftar }} />);
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Dibayar setelah kedaluwarsa" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("rf_13", null);
    });
    expect(screen.getByRole("button", { name: "Dibayar setelah kedaluwarsa" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("PP-270301-ZZZZZZ")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith("rf_13", "c2");
    expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(3);
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  test("antrean kosong dan galat 403 tampil dengan pesan dari kode", async () => {
    render(<AntreanRefund csrfToken="c" klien={{ daftar: () => ok({ item: [], berikutnya: null }) }} />);
    expect(await screen.findByText("Tidak ada dana yang perlu dikembalikan")).toBeTruthy();
    cleanup();
    render(<AntreanRefund csrfToken="c" klien={{ daftar: () => Promise.resolve(galatRefund(403, amplopGalat(RC.tidakDiizinkan))) }} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeTruthy();
  });
});
