import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienFaktur, galatFaktur, POLA_NOMOR_FAKTUR, type FakturPajak, type KlienFaktur } from "../../lib/invoice/faktur.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { FakturPajakInvoice } from "./FakturPajakInvoice.tsx";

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

const INVOICE = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const FAKTUR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3c";
const NOMOR = "010.000-26.12345678";

const faktur = (o: Partial<FakturPajak> = {}): FakturPajak => ({
  tax_invoice_ref_id: FAKTUR,
  tax_invoice_number: NOMOR,
  tax_invoice_date: "2026-12-15",
  status: "active",
  recorded_at: "2026-12-16T03:00:00Z",
  recorded_by_me: true,
  reversed_at: null,
  reversed_by_me: null,
  ...o,
});

const ok = (data: FakturPajak) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienFaktur>): KlienFaktur => ({ catat: tidakDipakai, balik: tidakDipakai, ...o });
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("klien nomor faktur pajak (US-1926 AC4-AC5)", () => {
  test("catat dan batalkan lewat BFF dengan token CSRF; pembalik tanpa badan", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname} csrf=${r.headers.get("x-csrf-token") ?? "-"} ${await r.text()}`.trim());
      return json(201, amplop(faktur()));
    });
    const k = buatKlienFaktur("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect((await k.catat(INVOICE, NOMOR, "2026-12-15")).ok).toBe(true);
    expect((await k.balik(INVOICE, FAKTUR)).ok).toBe(true);
    expect(dipanggil).toEqual([
      `POST /bff/backoffice/v1/corporate-invoices/${INVOICE}/tax-invoice-refs csrf=c {"tax_invoice_number":"${NOMOR}","tax_invoice_date":"2026-12-15"}`,
      `POST /bff/backoffice/v1/corporate-invoices/${INVOICE}/tax-invoice-refs/${FAKTUR}/reversal csrf=c`,
    ]);
  });

  test("negatif: 3005 berbeda untuk catat (belum Lunas) dan batalkan (sudah dibatalkan); 3260, 403, galat jaringan", async () => {
    expect(galatFaktur("catat", 409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/setelah invoice Lunas/);
    expect(galatFaktur("balik", 409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/sudah dibatalkan/);
    expect(galatFaktur("catat", 409, amplopGalat(RC.fakturPajakMasihBerlaku)).pesan).toMatch(/Batalkan nomor itu dulu/);
    expect(galatFaktur("catat", 403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Nomor faktur pajak hanya dapat dicatat sub-peran Keuangan.");
    const k = buatKlienFaktur("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(await k.catat(INVOICE, NOMOR, "2026-12-15")).toMatchObject({ ok: false, status: 503 });
  });

  test("pola nomor sama dengan server: 1-64 huruf/angka ASCII, titik, tanda hubung, garis miring", () => {
    for (const n of [NOMOR, "04002600000012345", "A/1", "7".repeat(64)]) expect(POLA_NOMOR_FAKTUR.test(n), n).toBe(true);
    for (const n of ["", "7".repeat(65), "010 000", "010_000", "０１０"]) expect(POLA_NOMOR_FAKTUR.test(n), n).toBe(false);
  });
});

describe("FakturPajakInvoice", () => {
  test("invoice Lunas tanpa nomor: formulir; isian diperiksa sebelum kirim; sukses memuat ulang detail", async () => {
    const catat = vi.fn(() => ok(faktur()));
    const onBerubah = vi.fn();
    const { container } = render(
      <FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="paid" faktur={[]} onBerubah={onBerubah} klien={klien({ catat })} />,
    );
    expect(screen.getByRole("heading", { name: "Faktur pajak klinik" })).toBeTruthy();
    expect(document.body.textContent).toContain("Ruang Sehat tidak menerbitkan faktur pajak");
    expect(await pelanggaranA11y(container)).toEqual([]);
    const simpan = screen.getByRole("button", { name: "Simpan nomor faktur" });
    fireEvent.click(simpan);
    expect(await screen.findByText("Isi nomor faktur pajak dari klinik.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Nomor faktur pajak"), { target: { value: "010 000" } });
    fireEvent.click(simpan);
    expect(await screen.findByText(/tanpa spasi/)).toBeTruthy();
    expect(catat).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Nomor faktur pajak"), { target: { value: `  ${NOMOR} ` } });
    fireEvent.change(screen.getByLabelText("Tanggal faktur pajak"), { target: { value: "2026-12-15" } });
    fireEvent.click(simpan);
    expect(await screen.findByText(/tersimpan dan tampil di invoice HR/)).toBeTruthy();
    expect(catat).toHaveBeenCalledTimes(1);
    expect(catat).toHaveBeenCalledWith(INVOICE, NOMOR, "2026-12-15");
    expect(onBerubah).toHaveBeenCalledTimes(1);
  });

  test("negatif AC5: invoice belum Lunas tanpa nomor tidak menampilkan formulir", () => {
    render(<FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="issued" faktur={[]} onBerubah={vi.fn()} klien={klien({})} />);
    expect(screen.getByText("Nomor faktur pajak dapat dicatat setelah invoice Lunas.")).toBeTruthy();
    expect(screen.queryByRole("form", { name: "Catat nomor faktur pajak" })).toBeNull();
  });

  test("negatif: galat server per isian dan kode 3260 tampil tanpa memuat ulang", async () => {
    const onBerubah = vi.fn();
    const catat = vi
      .fn()
      .mockReturnValueOnce(
        Promise.resolve({
          ok: false as const,
          status: 422,
          kode: RC.dataTidakValid,
          pesan: "Isian tidak valid.",
          isian: [{ field: "tax_invoice_date", message: "Tanggal faktur pajak tidak boleh setelah hari ini" }],
        }),
      )
      .mockReturnValueOnce(Promise.resolve(galatFaktur("catat", 409, amplopGalat(RC.fakturPajakMasihBerlaku))));
    render(<FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="paid" faktur={[]} onBerubah={onBerubah} klien={klien({ catat })} />);
    fireEvent.change(screen.getByLabelText("Nomor faktur pajak"), { target: { value: NOMOR } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan nomor faktur" }));
    expect(await screen.findByText("Tanggal faktur pajak tidak boleh setelah hari ini")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan nomor faktur" }));
    expect(await screen.findByText("Masih ada nomor yang berlaku")).toBeTruthy();
    expect(onBerubah).not.toHaveBeenCalled();
  });

  test("nomor berlaku: tampil dengan pencatat; batalkan lewat konfirmasi; riwayat nomor yang dibatalkan", async () => {
    const balik = vi.fn(() => ok(faktur({ status: "reversed", reversed_at: "2026-12-16T04:00:00Z", reversed_by_me: true })));
    const onBerubah = vi.fn();
    const lama = faktur({
      tax_invoice_ref_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3d",
      tax_invoice_number: "010.000-26.00000001",
      status: "reversed",
      reversed_at: "2026-12-16T02:00:00Z",
      reversed_by_me: false,
    });
    const { container } = render(
      <FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="paid" faktur={[faktur(), lama]} onBerubah={onBerubah} klien={klien({ balik })} />,
    );
    expect(screen.getByText(NOMOR)).toBeTruthy();
    expect(document.body.textContent).toContain("oleh Anda");
    expect(screen.queryByRole("button", { name: "Simpan nomor faktur" })).toBeNull();
    const riwayat = screen.getByRole("table", { name: "Riwayat nomor faktur pajak yang dibatalkan" });
    expect(within(riwayat).getByText("010.000-26.00000001")).toBeTruthy();
    expect(riwayat.textContent).toContain("oleh Keuangan lain");
    expect(await pelanggaranA11y(container)).toEqual([]);
    const pemicu = screen.getByRole("button", { name: "Batalkan nomor ini" });
    fireEvent.click(pemicu);
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(balik).not.toHaveBeenCalled();
    await waitFor(() => {
      expect(document.activeElement).toBe(pemicu);
    });
    fireEvent.click(pemicu);
    fireEvent.click(screen.getByRole("button", { name: "Batalkan nomor" }));
    expect(await screen.findByText(/tidak lagi tampil di invoice HR/)).toBeTruthy();
    expect(balik).toHaveBeenCalledWith(INVOICE, FAKTUR);
    expect(onBerubah).toHaveBeenCalledTimes(1);
  });

  test("invoice kembali Terbit dengan nomor berlaku: nomor tetap dapat dibatalkan, formulir tidak tampil", () => {
    render(<FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="issued" faktur={[faktur()]} onBerubah={vi.fn()} klien={klien({})} />);
    expect(screen.getByRole("button", { name: "Batalkan nomor ini" })).toBeTruthy();
    expect(screen.queryByText("Nomor faktur pajak dapat dicatat setelah invoice Lunas.")).toBeNull();
  });
});

// trace: TD-1700 (tabel detail Back Office di ponsel 390 px)
describe("riwayat faktur pajak di ponsel", () => {
  test("Nomor dibatalkan tetap; tanggal faktur dan waktu pembatalan berlabel di bawah nomor", () => {
    const lama = faktur({ tax_invoice_ref_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3d", tax_invoice_number: "010.000-26.00000001", status: "reversed", reversed_at: "2026-12-16T02:00:00Z", reversed_by_me: false });
    render(<FakturPajakInvoice csrfToken="c" invoiceId={INVOICE} statusInvoice="paid" faktur={[faktur(), lama]} onBerubah={vi.fn()} klien={klien({})} />);
    const riwayat = screen.getByRole("table", { name: "Riwayat nomor faktur pajak yang dibatalkan" });
    periksaTabelRingkas(riwayat, { tetap: ["Nomor dibatalkan"], sembunyi: ["Tanggal faktur", "Dibatalkan"], label: ["Tanggal faktur", "Dibatalkan"] });
    const ringkas = riwayat.querySelector(".rs-ringkas-ponsel")?.textContent ?? "";
    expect(ringkas).toContain(`Tanggal faktur${formatTanggal("2026-12-15")}`);
    expect(ringkas).toMatch(/Dibatalkan.+oleh Keuangan lain$/);
    // Negatif: nomor yang masih berlaku tidak masuk riwayat.
    expect(within(riwayat).queryByText(NOMOR)).toBeNull();
  });
});
