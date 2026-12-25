import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import {
  buatKlienTagihan,
  type InstruksiBayar,
  type KlienTagihan,
  type MetodeBayar,
  type PercobaanBayar,
  type PilihanBayar,
} from "../../lib/tagihan/klien.ts";
import { labelStatusBayar, PembayaranInvoice } from "./PembayaranInvoice.tsx";

// Ganti metode pembayaran invoice selama belum dibayar (owner 2026-12-18; pola US-802 AC4 pasien).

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

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PERCOBAAN_LAMA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40";
const PERCOBAAN_BARU = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a41";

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

const percobaan = (o: Partial<PercobaanBayar> = {}): PercobaanBayar => ({
  b2b_payment_attempt_id: PERCOBAAN_LAMA,
  method_code: "QRIS",
  method_display_name: "QRIS",
  invoice_amount_idr: 3_052_500,
  fee_idr: 0,
  amount_idr: 3_052_500,
  status: "instruction_issued",
  created_at: "2026-12-10T03:00:00Z",
  expires_at: "2026-12-10T04:00:00Z",
  ...o,
});

const aktif = (o: Partial<PilihanBayar> = {}): PilihanBayar => ({
  b2b_invoice_id: ID,
  invoice_amount_idr: 3_052_500,
  payable: true,
  methods: [QRIS, VA],
  attempt: percobaan(),
  ...o,
});

const instruksiBaru: InstruksiBayar = {
  attempt: percobaan({ b2b_payment_attempt_id: PERCOBAAN_BARU, method_code: VA.method_code, method_display_name: VA.display_name, fee_idr: 4_000, amount_idr: 3_056_500 }),
  redirect_url: "https://sandbox.doku.com/checkout-link-v2/baru",
};

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienTagihan>): KlienTagihan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  unduh: tidakDipakai,
  pilihanBayar: () => ok(aktif()),
  bayar: tidakDipakai,
  lanjutkan: tidakDipakai,
  simulasi: tidakDipakai,
  hasilSimulasi: tidakDipakai,
  ...o,
});

const tampilkan = (api: KlienTagihan, buka = vi.fn()) => {
  let n = 0;
  return render(
    <main>
      <PembayaranInvoice api={api} invoiceId={ID} bukaHalamanBayar={buka} buatKunci={() => `kunci-${String(++n)}`} galatAkses={vi.fn()} />
    </main>,
  );
};

describe("ganti metode pembayaran selama invoice belum dibayar", () => {
  // TD-1821: nama metode datang dari percobaan, bukan dari daftar metode yang ditawarkan sekarang.
  test("nama metode percobaan aktif tetap tampil walau metodenya tidak lagi ditawarkan atau berganti nama", async () => {
    const lama = percobaan({ method_code: "VIRTUAL_ACCOUNT_LAMA", method_display_name: "Virtual Account Bank Lama" });
    tampilkan(klien({ pilihanBayar: () => ok(aktif({ attempt: lama, methods: [{ ...QRIS, display_name: "QRIS Baru" }] })) }));
    const ringkasan = await screen.findByLabelText("Pembayaran terakhir");
    expect(ringkasan.textContent).toContain("Virtual Account Bank Lama");
    expect(ringkasan.textContent).not.toContain("QRIS Baru");
  });

  test("instruksi aktif: Lanjutkan dan Ganti metode; ganti memperingatkan, memilih metode lain, mengirim ID percobaan lama", async () => {
    const bayar = vi.fn<KlienTagihan["bayar"]>(() => ok(instruksiBaru));
    const buka = vi.fn();
    const { container } = tampilkan(klien({ bayar }), buka);
    const ringkasan = await screen.findByLabelText("Pembayaran terakhir");
    expect(ringkasan.textContent).toContain("Menunggu pembayaran");
    expect(ringkasan.textContent).toContain("QRIS");
    expect(screen.getByRole("button", { name: "Lanjutkan pembayaran" })).toBeTruthy();
    // Sebelum ganti: tidak ada pilihan metode (HR tidak membuat instruksi kedua tanpa sengaja).
    expect(screen.queryByRole("group")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Ganti metode pembayaran" }));
    const judul = await screen.findByRole("heading", { name: "Ganti metode pembayaran" });
    await waitFor(() => {
      expect(document.activeElement).toBe(judul);
    });
    expect(screen.getByText("Instruksi sebelumnya akan dibatalkan")).toBeTruthy();
    // Owner 2026-12-18 (TD-756(d)): dana ke instruksi lama tetap melunasi; peringatan tidak lagi menyatakan sebaliknya.
    const peringatan = screen.getByText(/Bayar hanya lewat instruksi baru/);
    expect(peringatan.textContent).toContain("Bila Anda sudah terlanjur membayar instruksi lama, invoice tetap tercatat lunas");
    expect(peringatan.textContent).toContain("jangan membayar keduanya");
    expect(peringatan.textContent).not.toContain("tidak otomatis melunasi");
    const grup = screen.getByRole("group", { name: "Metode pembayaran baru" });
    // Metode lain dipilih lebih dulu.
    expect(within(grup).getByRole<HTMLInputElement>("radio", { name: "Virtual Account Bank Contoh" }).checked).toBe(true);
    expect(within(grup).getByRole("radio", { name: "QRIS" }).closest("label")?.textContent).toContain("Metode saat ini");
    expect(screen.getByLabelText("Rincian pembayaran").textContent).toContain("3.056.500");
    expect(screen.queryByRole("button", { name: "Lanjutkan pembayaran" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: /Ganti dan bayar/ }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith("https://sandbox.doku.com/checkout-link-v2/baru");
    });
    expect(bayar).toHaveBeenCalledWith(ID, VA, "kunci-1", PERCOBAAN_LAMA);
  });

  test("Batal kembali ke instruksi aktif tanpa membuat pembayaran; metode yang sama tetap boleh dipilih", async () => {
    const bayar = vi.fn<KlienTagihan["bayar"]>(() => ok(instruksiBaru));
    tampilkan(klien({ bayar }));
    fireEvent.click(await screen.findByRole("button", { name: "Ganti metode pembayaran" }));
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(screen.getByRole("button", { name: "Lanjutkan pembayaran" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Ganti metode pembayaran" })).toBeNull();
    expect(bayar).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Ganti metode pembayaran" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Metode pembayaran baru" })).getByRole("radio", { name: "QRIS" }));
    fireEvent.click(screen.getByRole("button", { name: /Ganti dan bayar/ }));
    await waitFor(() => {
      expect(bayar).toHaveBeenCalledWith(ID, QRIS, "kunci-1", PERCOBAAN_LAMA);
    });
  });

  test("negatif: instruksi sudah berubah dari tab lain (3152) = info, panel ganti ditutup, instruksi terbaru dimuat", async () => {
    const pilihanBayar = vi
      .fn<KlienTagihan["pilihanBayar"]>()
      .mockImplementationOnce(() => ok(aktif()))
      .mockImplementation(() => ok(aktif({ attempt: percobaan({ b2b_payment_attempt_id: PERCOBAAN_BARU, method_code: VA.method_code, method_display_name: VA.display_name }) })));
    const bayar = vi.fn<KlienTagihan["bayar"]>(() => Promise.resolve(galat(409, amplopGalat(RC.instruksiBayarAktif))));
    const buka = vi.fn();
    tampilkan(klien({ pilihanBayar, bayar }), buka);
    fireEvent.click(await screen.findByRole("button", { name: "Ganti metode pembayaran" }));
    fireEvent.click(screen.getByRole("button", { name: /Ganti dan bayar/ }));
    expect(await screen.findByText(/baru saja berubah/)).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Ganti metode pembayaran" })).toBeNull();
    await waitFor(() => {
      expect(screen.getByLabelText("Pembayaran terakhir").textContent).toContain("Virtual Account Bank Contoh");
    });
    expect(pilihanBayar).toHaveBeenCalledTimes(2);
    expect(buka).not.toHaveBeenCalled();
  });

  test("negatif: timeout saat ganti memakai kunci yang sama; invoice tidak dapat dibayar (3153) menutup panel ganti", async () => {
    const bayar = vi
      .fn<KlienTagihan["bayar"]>()
      .mockImplementationOnce(() => Promise.resolve(galat(504, amplopGalat(RC.gatewayTimeout))))
      .mockImplementationOnce(() => Promise.resolve(galat(409, amplopGalat(RC.invoiceTidakDapatDibayar))));
    const pilihanBayar = vi
      .fn<KlienTagihan["pilihanBayar"]>()
      .mockImplementationOnce(() => ok(aktif()))
      .mockImplementation(() => ok(aktif({ payable: false, methods: [], attempt: percobaan({ status: "captured" }) })));
    tampilkan(klien({ pilihanBayar, bayar }));
    fireEvent.click(await screen.findByRole("button", { name: "Ganti metode pembayaran" }));
    fireEvent.click(screen.getByRole("button", { name: /Ganti dan bayar/ }));
    expect(await screen.findByText(/tidak akan dibuat dua kali/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Ganti dan bayar/ }));
    expect(await screen.findByText("Invoice ini tidak dapat dibayar.")).toBeTruthy();
    expect(bayar.mock.calls.map((c) => [c[2], c[3]])).toEqual([
      ["kunci-1", PERCOBAAN_LAMA],
      ["kunci-1", PERCOBAAN_LAMA],
    ]);
    await waitFor(() => {
      expect(screen.getByText("Pembayaran diterima")).toBeTruthy();
    });
    expect(screen.queryByRole("button", { name: "Ganti metode pembayaran" })).toBeNull();
  });

  test("tanpa Ganti metode bila invoice tidak lagi dapat dibayar atau tanpa metode; hanya Lanjutkan", async () => {
    tampilkan(klien({ pilihanBayar: () => ok(aktif({ payable: false, methods: [] })) }));
    expect(await screen.findByRole("button", { name: "Lanjutkan pembayaran" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Ganti metode pembayaran" })).toBeNull();
  });

  test("label status percobaan yang dibatalkan karena ganti metode", () => {
    expect(labelStatusBayar(percobaan({ status: "cancelled" }))).toBe("Dibatalkan karena metode pembayaran diganti");
  });

  test("klien: ID percobaan yang diganti dikirim hanya saat ganti metode", async () => {
    const badan: unknown[] = [];
    const f = vi.fn(async (r: Request) => {
      badan.push(await r.json());
      return new Response(JSON.stringify(amplop(instruksiBaru)), { status: 200, headers: { "content-type": "application/json" } });
    });
    const k = buatKlienTagihan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    await k.bayar(ID, VA, "kunci-a");
    await k.bayar(ID, VA, "kunci-b", PERCOBAAN_LAMA);
    expect(badan).toEqual([
      { idempotency_key: "kunci-a", method_code: VA.method_code, payment_method_fee_id: VA.payment_method_fee_id, fee_idr: 4_000 },
      {
        idempotency_key: "kunci-b",
        method_code: VA.method_code,
        payment_method_fee_id: VA.payment_method_fee_id,
        fee_idr: 4_000,
        replaces_b2b_payment_attempt_id: PERCOBAAN_LAMA,
      },
    ]);
  });
});
