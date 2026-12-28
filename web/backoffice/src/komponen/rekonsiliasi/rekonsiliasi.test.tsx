import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienRekonsiliasi,
  galatRekonsiliasi,
  type DetailRekonsiliasi as Detail,
  type ItemRekonsiliasi,
  type KlienRekonsiliasi,
  type PutaranRekonsiliasi,
} from "../../lib/rekonsiliasi/klien.ts";
import { formatSelisih, labelPenyedia, labelTingkat, namaMetode, ringkasTingkat, temuan } from "../../lib/rekonsiliasi/model.ts";
import { DaftarRekonsiliasi } from "./DaftarRekonsiliasi.tsx";
import { DetailRekonsiliasi } from "./DetailRekonsiliasi.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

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

const putaran = (o: Partial<PutaranRekonsiliasi> = {}): PutaranRekonsiliasi => ({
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
  ...o,
});

const item = (o: Partial<ItemRekonsiliasi> = {}): ItemRekonsiliasi => ({
  b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a30",
  b2b_invoice_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31",
  invoice_number: "IV-270105-7K3QXP",
  company_legal_name: "PT Contoh Sejahtera",
  gateway_order_ref: "KP-270105-5M8RTQ",
  method_code: "QRIS",
  method_name: "QRIS",
  amount_idr: 1221000,
  check_kind: "status_check",
  attempt_status: "instruction_issued",
  gateway_status: "paid",
  gateway_amount_idr: 1221000,
  finding: "settled_without_notification",
  severity: "high",
  locked_fee_idr: null,
  actual_fee_idr: null,
  fee_difference_idr: null,
  ...o,
});

const detail = (d: Partial<Detail> = {}): Detail => ({
  run: putaran(),
  items: [
    item(),
    item({
      b2b_payment_attempt_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40",
      invoice_number: "IV-270105-AAAAAA",
      check_kind: "capture",
      attempt_status: "captured",
      gateway_status: null,
      gateway_amount_idr: null,
      finding: "fee_difference",
      severity: "warning",
      locked_fee_idr: 8547,
      actual_fee_idr: 8987,
      fee_difference_idr: 440,
    }),
  ],
  ...d,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienRekonsiliasi>): KlienRekonsiliasi => ({ daftar: tidakDipakai, detail: tidakDipakai, jalankan: tidakDipakai, ...o });
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien rekonsiliasi pembayaran", () => {
  test("tingkat dan temuan dari kode; selisih bertanda; simulasi ditandai", () => {
    expect(["high", "warning", "info", "x"].map((s) => labelTingkat(s).label)).toEqual(["Tinggi", "Perlu dicek", "Catatan", "Tidak dikenal"]);
    expect(temuan("fee_difference").arti).toMatch(/Tagihan HR dan bagian klinik tidak diubah/);
    expect(temuan("settled_without_notification").judul).toBe("Dana tanpa notifikasi, invoice dilunasi");
    expect(temuan("kode_baru").judul).toBe("Temuan tidak dikenal");
    expect([440, -440, 0, 1500].map(formatSelisih)).toEqual(["+Rp440", "-Rp440", "Rp0", "+Rp1.500"]);
    expect(labelPenyedia("doku_simulation")).toEqual({ label: "DOKU simulasi", simulasi: true });
    expect(labelPenyedia("doku").simulasi).toBe(false);
    expect([ringkasTingkat(1, 3).label, ringkasTingkat(0, 2).label, ringkasTingkat(0, 0).label]).toEqual(["1 tinggi", "2 perlu dicek", "Bersih"]);
  });

  test("klien memanggil tiga endpoint lewat BFF dengan token CSRF; galat 3151 dan 403 dari kode", async () => {
    const panggilan: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      panggilan.push(`${r.method} ${u.pathname} ${r.headers.get("x-csrf-token") ?? ""}`);
      if (r.method === "POST") return json(201, amplop(detail()));
      return u.pathname.endsWith("corporate-payment-reconciliations") ? json(200, amplopDaftar([putaran()])) : json(200, amplop(detail()));
    });
    const k = buatKlienRekonsiliasi("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const d = await k.daftar();
    expect(d.ok && d.data[0]?.reconciliation_run_id).toBe(ID);
    const x = await k.detail(ID);
    expect(x.ok && x.data.items.length).toBe(2);
    const j = await k.jalankan();
    expect(j.ok && j.data.run.reconciliation_run_id).toBe(ID);
    expect(panggilan).toEqual([
      "GET /bff/backoffice/v1/corporate-payment-reconciliations c",
      `GET /bff/backoffice/v1/corporate-payment-reconciliations/${ID} c`,
      "POST /bff/backoffice/v1/corporate-payment-reconciliations c",
    ]);
    expect(galatRekonsiliasi(409, amplopGalat(RC.pembayaranBelumSiap)).pesan).toMatch(/belum dikonfigurasi/);
    expect(galatRekonsiliasi(403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Menu ini hanya untuk sub-peran Keuangan.");
    const putus = buatKlienRekonsiliasi("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect((await putus.daftar()).ok).toBe(false);
  });
});

describe("layar rekonsiliasi pembayaran", () => {
  // trace: TD-1542 (daftar rekonsiliasi di ponsel 390 px: Tanggal bisnis dan Temuan tetap, sisanya berlabel), TD-2540 (Lihat di bawah lencana)
  test("daftar menampilkan putaran, temuan, label SIMULASI, dan batas laporan; Jalankan sekarang membuka hasil", async () => {
    const buka = vi.fn();
    const jalankan = vi.fn(() => ok(detail({ run: putaran({ trigger_kind: "manual" }) })));
    const { container } = render(<DaftarRekonsiliasi csrfToken="c" buka={buka} klien={klien({ daftar: () => ok([putaran()]), jalankan })} />);
    const tabel = await screen.findByRole("table");
    // Jenis dan label SIMULASI di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(within(tabel).getAllByText("Job harian")).toHaveLength(2);
    expect(within(tabel).getByText("1 tinggi")).toBeTruthy();
    // TD-2500: lencana temuan pendek tidak dipecah dua baris di 390 px (aturan bersama `.rs-badge--utuh`, dibuktikan E2E).
    expect(within(tabel).getByText("1 tinggi").closest(".rs-badge")?.classList.contains("rs-badge--utuh")).toBe(true);
    expect(within(tabel).getAllByText("SIMULASI")).toHaveLength(2);
    // TD-2503: jalan ke detail lewat "Lihat ›" seperti daftar Back Office lain; tanggal bisnis bukan lagi tautan.
    const tautan = within(tabel).getAllByRole("link");
    expect(tautan).toHaveLength(1);
    expect(tautan[0]?.textContent).toBe("Lihat");
    expect(tautan[0]?.className).toBe("bo-tautan-baris");
    expect(tautan[0]?.getAttribute("href")).toBe(`/rekonsiliasi-pembayaran/${ID}`);
    expect(tautan[0]?.getAttribute("aria-label")).toMatch(/^Buka putaran .+, Job harian, selesai .+ WIB$/);
    periksaTabelRingkas(tabel, {
      tetap: ["Tanggal bisnis", "Temuan", "Aksi"],
      sembunyi: ["Jenis", "Percobaan dicek", "Pelunasan dibandingkan", "Selesai"],
      label: ["Jenis", "Percobaan dicek", "Pelunasan dibandingkan", "Selesai"],
      aksiBawah: true,
    });
    // TD-2540: di ponsel lencana temuan kanan atas dan "Lihat ›" tepat di bawahnya (kisi `bo-tabel--lihat-kanan`).
    expect(tabel.classList.contains("bo-tabel--lihat-kanan")).toBe(true);
    expect(within(tabel).getByText("1 tinggi").closest("td")?.classList.contains("rs-sel-status")).toBe(true);
    expect(tautan[0]?.closest("td")?.classList.contains("rs-sel-aksi")).toBe(true);
    expect(screen.getByText(/Pencocokan pelunasan dengan jurnal/)).toBeTruthy();
    expect(screen.getByText(/sumber laporan dari payment gateway belum ditetapkan/)).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: /Jalankan sekarang/ }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith(`/rekonsiliasi-pembayaran/${ID}`);
    });
    expect(jalankan).toHaveBeenCalledTimes(1);
  });

  test("Jalankan sekarang tanpa payment gateway terpasang: pesan dari kode 3151, tanpa navigasi", async () => {
    const buka = vi.fn();
    render(
      <DaftarRekonsiliasi
        csrfToken="c"
        buka={buka}
        klien={klien({ daftar: () => ok([]), jalankan: () => Promise.resolve(galatRekonsiliasi(409, amplopGalat(RC.pembayaranBelumSiap))) })}
      />,
    );
    expect(await screen.findByText("Belum ada putaran rekonsiliasi")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Jalankan sekarang/ }));
    expect(await screen.findByText(/belum dikonfigurasi di server ini/)).toBeTruthy();
    expect(buka).not.toHaveBeenCalled();
  });

  test("bukan Keuangan: daftar gagal dengan pesan 403", async () => {
    render(<DaftarRekonsiliasi csrfToken="c" klien={klien({ daftar: () => Promise.resolve(galatRekonsiliasi(403, amplopGalat(RC.tidakDiizinkan))) })} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeTruthy();
  });

  test("detail memisahkan cek status dan biaya, menandai temuan tinggi dan selisih biaya", async () => {
    const { container } = render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien({ detail: () => ok(detail()) })} />);
    expect(await screen.findByRole("heading", { level: 1, name: /Rekonsiliasi/ })).toBeTruthy();
    expect(screen.getByText("Ada temuan tingkat tinggi")).toBeTruthy();
    const cek = screen.getByRole("region", { name: "Cek status percobaan pembayaran" });
    expect(within(cek).getAllByText("Dana tanpa notifikasi, invoice dilunasi")).toBeTruthy();
    expect(within(cek).getByText("Tinggi")).toBeTruthy();
    const biaya = screen.getByRole("region", { name: "Biaya payment gateway per pelunasan" });
    expect(within(biaya).getAllByText("+Rp440")).toBeTruthy();
    expect(within(biaya).getAllByText("Rp8.547")).toBeTruthy();
    expect(within(biaya).getAllByText("Rp8.987")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: TD-2502 (Keuangan membaca nama metode, bukan kode metode mentah)
  test("detail menampilkan nama metode dari API, bukan kode metode mentah", async () => {
    const va = item({ method_code: "VIRTUAL_ACCOUNT_UJI", method_name: "Virtual Account Uji" });
    render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien({ detail: () => ok(detail({ items: [va] })) })} />);
    const cek = await screen.findByRole("region", { name: "Cek status percobaan pembayaran" });
    expect(within(cek).getByText("Virtual Account Uji · KP-270105-5M8RTQ")).toBeTruthy();
    expect(cek.textContent).not.toContain("VIRTUAL_ACCOUNT_UJI");
  });

  test("negatif: nama metode kosong atau tidak ada: kode metode jadi cadangan, bukan sel kosong", () => {
    expect(namaMetode({ method_code: "VIRTUAL_ACCOUNT_UJI", method_name: "Virtual Account Uji" })).toBe("Virtual Account Uji");
    expect(namaMetode({ method_code: "VIRTUAL_ACCOUNT_UJI", method_name: "  " })).toBe("VIRTUAL_ACCOUNT_UJI");
    expect(namaMetode({ method_code: "QRIS", method_name: null })).toBe("QRIS");
    expect(namaMetode({ method_code: "QRIS" })).toBe("QRIS");
  });

  test("detail tanpa temuan dan putaran tidak ditemukan", async () => {
    render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien({ detail: () => ok(detail({ items: [], run: putaran({ high_count: 0, warning_count: 0 }) })) })} />);
    expect(await screen.findByText("Tidak ada yang perlu dicocokkan")).toBeTruthy();
    cleanup();
    render(<DetailRekonsiliasi csrfToken="c" putaranId={ID} klien={klien({ detail: () => Promise.resolve(galatRekonsiliasi(404, amplopGalat(RC.tidakDitemukan))) })} />);
    expect(await screen.findByText("Putaran tidak ditemukan")).toBeTruthy();
  });
});
