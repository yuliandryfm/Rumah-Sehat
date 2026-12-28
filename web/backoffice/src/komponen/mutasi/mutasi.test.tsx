import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienMutasi,
  galatMutasi,
  type Alokasi,
  type DetailMutasi as Detail,
  type InvoiceTerbuka,
  type ItemPersetujuan,
  type KlienMutasi,
  type Mutasi,
} from "../../lib/mutasi/klien.ts";
import { judulLangkah, labelStatusCatatan, nilaiBaris, pengirimCocok, uraiRupiah } from "../../lib/mutasi/model.ts";
import { PenyediaAntrean, type KlienBeranda } from "../PenyediaAntrean.tsx";
import { AntreanPersetujuan } from "./AntreanPersetujuan.tsx";
import { DetailMutasi } from "./DetailMutasi.tsx";
import { FormAlokasi } from "./FormAlokasi.tsx";
import { FormCatatMutasi } from "./FormCatatMutasi.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { pasangLayar } from "../fokus-panel-uji.ts";
import { DaftarMutasi } from "./DaftarMutasi.tsx";

const router = { push: vi.fn(), refresh: vi.fn() };
vi.mock("next/navigation", () => ({ usePathname: () => "/mutasi-bank", useRouter: () => router }));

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

const MUTASI = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01";
const INV_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02";
const INV_B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03";
const ALOK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a04";
const PT_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a05";
const PT_B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a06";

const mutasi = (o: Partial<Mutasi> = {}): Mutasi => ({
  bank_statement_entry_id: MUTASI,
  status: "effective",
  version: 2,
  value_date: "2026-12-07",
  bank_reference: "MLN0712-91388",
  amount_idr: 3_090_000,
  payer_name: "CV CAHAYA MANDIRI",
  payer_account_last4: "0918",
  transfer_note: "IV-261203-H8NX2D",
  destination_bank_name: "Bank Contoh",
  destination_account_last4: "4821",
  allocated_idr: 0,
  effective_allocated_idr: 0,
  unallocated_idr: 3_090_000,
  allocation_state: "unallocated",
  recorded_at: "2026-12-07T02:12:00Z",
  recorded_by_me: false,
  ...o,
});

const alokasi = (o: Partial<Alokasi> = {}): Alokasi => ({
  b2b_payment_allocation_id: ALOK,
  b2b_invoice_id: INV_A,
  bank_statement_entry_id: MUTASI,
  bank_reference: "MLN0712-91388",
  value_date: "2026-12-07",
  payer_name: "CV CAHAYA MANDIRI",
  invoice_number: "IV-261203-H8NX2D",
  corporate_client_id: PT_A,
  company_legal_name: "CV Cahaya Mandiri Teknik",
  amount_idr: 2_590_000,
  status: "effective",
  version: 2,
  cross_company_acknowledged: false,
  recorded_by_me: true,
  last_step_by_me: false,
  last_reason_code: null,
  invoice_status: "paid",
  recorded_at: "2026-12-07T03:30:00Z",
  ...o,
});

const detail = (m: Mutasi = mutasi(), allocations: readonly Alokasi[] = []): Detail => ({
  entry: m,
  last_step_by_me: false,
  history: [
    { version: 1, from_status: null, to_status: "pending_approval", reason_code: null, by_me: true, at: "2026-12-07T02:12:00Z" },
    { version: 2, from_status: "pending_approval", to_status: "effective", reason_code: null, by_me: false, at: "2026-12-07T02:40:00Z" },
  ],
  allocations: [...allocations],
});

const invoice = (o: Partial<InvoiceTerbuka> = {}): InvoiceTerbuka => ({
  b2b_invoice_id: INV_A,
  invoice_number: "IV-261203-H8NX2D",
  corporate_client_id: PT_A,
  company_legal_name: "CV Cahaya Mandiri Teknik",
  service_name: "MCU Karyawan Paket Dasar",
  due_date: "2026-12-17",
  total_idr: 7_590_000,
  paid_idr: 5_000_000,
  pending_idr: 0,
  remaining_idr: 2_590_000,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string) => Promise.resolve(galatMutasi(status, amplopGalat(kode)));
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienMutasi>): KlienMutasi => ({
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
  invoice: tidakDipakai,
  ...o,
});

describe("model mutasi", () => {
  test("uraiRupiah menerima Rupiah bulat dan menolak sen, minus, dan teks", () => {
    expect(uraiRupiah("3.090.000")).toBe(3_090_000);
    expect(uraiRupiah("Rp 3.090.000")).toBe(3_090_000);
    expect(uraiRupiah("3090000")).toBe(3_090_000);
    for (const t of ["3.090.000,50", "-100", "3.09.000", "abc", "", "1e6"]) expect(uraiRupiah(t), t).toBeNull();
  });

  test("nilaiBaris: pas, kurang, lebih dari sisa tagihan (Q2 = b), tidak valid", () => {
    expect(nilaiBaris(2_590_000, 2_590_000, "2.590.000")).toEqual({ jenis: "pas" });
    expect(nilaiBaris(1_000_000, 2_590_000, "1.000.000")).toEqual({ jenis: "kurang", kurang: 1_590_000 });
    expect(nilaiBaris(3_090_000, 2_590_000, "3.090.000")).toEqual({ jenis: "lebih", maks: 2_590_000 });
    expect(nilaiBaris(null, 2_590_000, "x")).toEqual({ jenis: "tidak-valid" });
    expect(nilaiBaris(0, 2_590_000, "0")).toEqual({ jenis: "tidak-valid" });
    expect(nilaiBaris(null, 2_590_000, " ")).toEqual({ jenis: "kosong" });
  });

  test("pengirimCocok mengabaikan bentuk usaha, huruf, spasi; nama terpotong tetap cocok; kosong tidak pernah cocok", () => {
    expect(pengirimCocok("CV CAHAYA MANDIRI", "CV Cahaya Mandiri Teknik")).toBe(true);
    expect(pengirimCocok("PT. Bumi Karya", "Bumi Karya Persada, Tbk")).toBe(true);
    expect(pengirimCocok("BAMBANG S", "PT Bumi Karya Persada")).toBe(false);
    expect(pengirimCocok("PT", "PT Bumi")).toBe(false);
  });

  test("status tidak dikenal netral; judul langkah dari status", () => {
    expect(labelStatusCatatan("baru_dari_server")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(judulLangkah("Mutasi", null, "pending_approval")).toBe("Mutasi dicatat");
    expect(judulLangkah("Alokasi", "reversal_pending", "reversed")).toBe("Pembalik alokasi disetujui");
    expect(judulLangkah("Alokasi", "reversal_pending", "effective")).toBe("Pembalik alokasi ditolak");
  });

  test("galat dipilih dari kode, bukan isi mentah", () => {
    expect(galatMutasi(409, amplopGalat(RC.pemisahanTugasPembayaran, undefined, "<b>mentah</b>")).pesan).toContain("Anda yang mencatat");
    expect(galatMutasi(409, amplopGalat(RC.lintasPerusahaanBelumDikonfirmasi)).pesan).toContain("lintas perusahaan");
    expect(galatMutasi(500, null).pesan).toBe("Permintaan gagal. Coba lagi.");
  });
});

describe("klien mutasi", () => {
  test("catat: slot, unggah tanpa cookie ke object storage, lalu catat dengan ID slot", async () => {
    const panggilan: { url: string; method: string; body: unknown }[] = [];
    const fetchBff = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      const body: unknown = r.method === "POST" ? await r.json() : null;
      panggilan.push({ url: new URL(r.url).pathname, method: r.method, body });
      if (r.url.endsWith("/bank-transfer-proof-upload-slots")) {
        return Response.json(
          amplop({ upload_slot_id: "slot-1", expires_at: "2026-12-07T05:00:00Z", method: "post", url: "https://unggah.contoh/b", fields: [{ name: "key", value: "k" }], headers: [] }),
          { status: 201 },
        );
      }
      return Response.json(amplop({ id: MUTASI, status: "pending_approval", version: 1 }), { status: 201 });
    });
    const fetchUnggah = vi.fn(() => Promise.resolve(new Response(null, { status: 204 })));
    const k = buatKlienMutasi("csrf", { basis: "http://bff.uji/bff", fetch: fetchBff, fetchUnggah });
    const h = await k.catat(
      { value_date: "2026-12-07", bank_reference: "MLN1", amount_idr: 1000, payer_name: "PT A", payer_account_last4: "0918", transfer_note: null },
      new File(["x"], "bukti.png", { type: "image/png" }),
    );
    expect(h.ok).toBe(true);
    expect(fetchUnggah).toHaveBeenCalledTimes(1);
    const opsi = (fetchUnggah.mock.calls[0] as unknown as [string, RequestInit])[1];
    expect(opsi.credentials).toBe("omit");
    expect(panggilan.map((p) => p.url)).toEqual(["/bff/backoffice/v1/bank-transfer-proof-upload-slots", "/bff/backoffice/v1/bank-statement-entries"]);
    expect(panggilan[1]?.body).toMatchObject({ upload_slot_id: "slot-1", payer_account_last4: "0918" });
  });

  test("unggah gagal: tidak mencatat mutasi", async () => {
    const fetchBff = vi.fn(() =>
      Promise.resolve(Response.json(amplop({ upload_slot_id: "s", expires_at: "x", method: "put", url: "https://u/b", fields: [], headers: [] }), { status: 201 })),
    );
    const k = buatKlienMutasi("csrf", { basis: "http://bff.uji/bff", fetch: fetchBff, fetchUnggah: () => Promise.resolve(new Response(null, { status: 403 })) });
    const h = await k.catat(
      { value_date: "2026-12-07", bank_reference: "MLN1", amount_idr: 1000, payer_name: "PT A", payer_account_last4: "0918", transfer_note: null },
      new File(["x"], "b.pdf", { type: "application/pdf" }),
    );
    expect(h.ok).toBe(false);
    expect(fetchBff).toHaveBeenCalledTimes(1);
  });
});

describe("FormCatatMutasi", () => {
  test("validasi per isian tanpa memanggil API; transfer ganda 3140 ditandai di referensi", async () => {
    const catat = vi.fn(() => gagal(409, RC.mutasiSudahTercatat));
    render(<FormCatatMutasi csrfToken="c" klien={klien({ pengaturan: () => ok({ active: true, bank_name: "Bank Contoh", account_last4: "4821" }), catat })} />);
    await screen.findByDisplayValue("Bank Contoh •••• 4821");
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(await screen.findByText("Isi tepat 4 digit terakhir rekening pengirim.")).toBeTruthy();
    expect(catat).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("Referensi bank"), { target: { value: "MLN0612-90417" } });
    fireEvent.change(screen.getByLabelText("Nominal (Rp)"), { target: { value: "13.150.000" } });
    fireEvent.change(screen.getByLabelText("Nama pengirim"), { target: { value: "PT MITRA AGRO LESTARI" } });
    fireEvent.change(screen.getByLabelText("4 digit terakhir rekening pengirim"), { target: { value: "12a2246" } });
    expect(screen.getByLabelText<HTMLInputElement>("4 digit terakhir rekening pengirim").value).toBe("1222");
    fireEvent.change(screen.getByLabelText("Berkas bukti transfer"), { target: { files: [new File(["x"], "b.pdf", { type: "application/pdf" })] } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(await screen.findByText("Mutasi ini sudah tercatat")).toBeTruthy();
    expect(screen.getByText("Referensi ini sudah tercatat untuk tanggal valuta dan rekening yang sama.")).toBeTruthy();
    expect(catat).toHaveBeenCalledWith(expect.objectContaining({ amount_idr: 13_150_000, payer_account_last4: "1222", transfer_note: null }), expect.any(File));
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });
});

describe("FormAlokasi", () => {
  const dasar = (o: Partial<KlienMutasi> = {}) =>
    klien({
      detail: () => ok(detail()),
      invoiceTerbuka: () => ok([invoice(), invoice({ b2b_invoice_id: INV_B, invoice_number: "IV-261120-Q2ZP5V", corporate_client_id: PT_B, company_legal_name: "PT Bumi Karya Persada", paid_idr: 0, total_idr: 7_590_000, remaining_idr: 7_590_000 })]),
      ...o,
    });

  test("nominal di atas sisa tagihan ditolak (Q2 = b) dan tombol isi sisa memperbaikinya", async () => {
    const alokasikan = vi.fn(() => ok({ b2b_payment_allocation_ids: [ALOK], replayed: false }));
    const selesai = vi.fn();
    render(<FormAlokasi csrfToken="c" entryId={MUTASI} kunci="k-1" klien={dasar({ alokasikan })} onTersimpan={selesai} />);
    fireEvent.click(await screen.findByLabelText("Pilih IV-261203-H8NX2D"));
    fireEvent.change(screen.getByLabelText("Nominal untuk IV-261203-H8NX2D"), { target: { value: "3.090.000" } });
    expect(screen.getByText(/Maksimal sebesar sisa tagihan Rp2\.590\.000/)).toBeTruthy();
    const simpan = screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" });
    expect((simpan as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: /^Isi Rp/ }));
    expect(screen.getByText("Pas. Invoice Lunas setelah disetujui.")).toBeTruthy();
    expect(screen.getByText("Sisa transfer tetap di mutasi")).toBeTruthy();
    fireEvent.click(simpan);
    await waitFor(() => {
      expect(selesai).toHaveBeenCalled();
    });
    expect(alokasikan).toHaveBeenCalledWith(MUTASI, "k-1", [{ b2b_invoice_id: INV_A, amount_idr: 2_590_000 }], false);
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });

  test("total melebihi sisa mutasi: galat dan tombol mati", async () => {
    render(<FormAlokasi csrfToken="c" entryId={MUTASI} klien={dasar()} />);
    fireEvent.click(await screen.findByLabelText("Pilih IV-261203-H8NX2D"));
    fireEvent.change(screen.getByLabelText("Nominal untuk IV-261203-H8NX2D"), { target: { value: "2.590.000" } });
    fireEvent.click(screen.getByLabelText("Pilih IV-261120-Q2ZP5V"));
    fireEvent.change(screen.getByLabelText("Nominal untuk IV-261120-Q2ZP5V"), { target: { value: "1.000.000" } });
    expect(screen.getByText(/Total alokasi melebihi sisa mutasi/)).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Simpan dan kirim untuk persetujuan" }).disabled).toBe(true);
  });

  test("lintas perusahaan (Q5 = A): peringatan dan centang wajib, konfirmasi dikirim", async () => {
    const alokasikan = vi.fn(() => ok({ b2b_payment_allocation_ids: [ALOK], replayed: false }));
    render(<FormAlokasi csrfToken="c" entryId={MUTASI} kunci="k-2" klien={dasar({ alokasikan })} onTersimpan={vi.fn()} />);
    fireEvent.click(await screen.findByLabelText("Pilih IV-261120-Q2ZP5V"));
    fireEvent.change(screen.getByLabelText("Nominal untuk IV-261120-Q2ZP5V"), { target: { value: "1.000.000" } });
    expect(screen.getByText("Alokasi lintas perusahaan")).toBeTruthy();
    const simpan = screen.getByRole<HTMLButtonElement>("button", { name: "Simpan dan kirim untuk persetujuan" });
    expect(simpan.disabled).toBe(true);
    fireEvent.click(screen.getByLabelText(/Saya sudah memastikan transfer ini/));
    expect(simpan.disabled).toBe(false);
    fireEvent.click(simpan);
    await waitFor(() => {
      expect(alokasikan).toHaveBeenCalledWith(MUTASI, "k-2", [{ b2b_invoice_id: INV_B, amount_idr: 1_000_000 }], true);
    });
  });

  test("galat server ditampilkan dari kode", async () => {
    render(<FormAlokasi csrfToken="c" entryId={MUTASI} klien={dasar({ alokasikan: () => gagal(409, RC.alokasiMelebihiMutasi) })} />);
    fireEvent.click(await screen.findByLabelText("Pilih IV-261203-H8NX2D"));
    fireEvent.change(screen.getByLabelText("Nominal untuk IV-261203-H8NX2D"), { target: { value: "1.000" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(await screen.findByText("Total alokasi melebihi sisa mutasi. Kurangi salah satu alokasi.")).toBeTruthy();
  });
});

describe("DetailMutasi", () => {
  test("balik mutasi mati selama ada alokasi; pembalik alokasi invoice Lunas memperingatkan dan wajib alasan", async () => {
    const balikAlokasi = vi.fn(() => ok({ id: ALOK, status: "reversal_pending" as const, version: 3 }));
    let panggil = 0;
    const d = detail(mutasi({ allocated_idr: 2_590_000, unallocated_idr: 500_000, allocation_state: "needs_follow_up" }), [alokasi()]);
    render(
      <DetailMutasi
        csrfToken="c"
        entryId={MUTASI}
        klien={klien({
          detail: () => {
            panggil += 1;
            return ok(d);
          },
          balikAlokasi,
        })}
      />,
    );
    const balikMutasi = await screen.findByRole("button", { name: "Balik mutasi" });
    expect((balikMutasi as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Perlu tindak lanjut: sisa Rp500\.000/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Balik alokasi ke IV-261203-H8NX2D" }));
    expect(screen.getByText("Invoice ini sudah Lunas")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Kirim pembalik untuk persetujuan" }));
    expect(await screen.findByText("Pilih alasan pembalik.")).toBeTruthy();
    expect(balikAlokasi).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Alasan pembalik"), { target: { value: "wrong_invoice" } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim pembalik untuk persetujuan" }));
    await waitFor(() => {
      expect(balikAlokasi).toHaveBeenCalledWith(ALOK, "wrong_invoice");
    });
    expect(panggil).toBe(2);
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });

  test("pembalik ditolak 3144 (pesanan sudah terjadwal) tampil dari kode", async () => {
    render(<DetailMutasi csrfToken="c" entryId={MUTASI} klien={klien({ detail: () => ok(detail(mutasi(), [alokasi()])), balikAlokasi: () => gagal(409, RC.pembalikAlokasiDitolak) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Balik alokasi ke IV-261203-H8NX2D" }));
    fireEvent.change(screen.getByLabelText("Alasan pembalik"), { target: { value: "wrong_amount" } });
    fireEvent.click(screen.getByRole("button", { name: "Kirim pembalik untuk persetujuan" }));
    expect(await screen.findByText(/pesanan sudah dijadwalkan atau selesai/)).toBeTruthy();
  });

  test("bukti dibuka lewat URL dari server", async () => {
    const buka = vi.fn();
    render(<DetailMutasi csrfToken="c" entryId={MUTASI} bukaUrl={buka} klien={klien({ detail: () => ok(detail()), bukaBukti: () => ok({ url: "https://unduh.contoh/x" }) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Buka bukti" }));
    await waitFor(() => {
      expect(buka).toHaveBeenCalledWith("https://unduh.contoh/x");
    });
  });
});

describe("AntreanPersetujuan", () => {
  const item = (o: Partial<ItemPersetujuan> = {}): ItemPersetujuan => ({
    kind: "bank_statement_entry",
    id: MUTASI,
    status: "pending_approval",
    version: 1,
    bank_statement_entry_id: MUTASI,
    bank_reference: "MLN0712-91002",
    value_date: "2026-12-07",
    payer_name: "PT BUMI KARYA PERSADA",
    entry_amount_idr: 18_975_000,
    amount_idr: 18_975_000,
    requested_by_me: false,
    requested_at: "2026-12-07T02:12:00Z",
    ...o,
  });

  test("setujui wajib centang rekening koran, tolak wajib alasan", async () => {
    const putuskanMutasi = vi.fn(() => ok({ id: MUTASI, status: "effective" as const, version: 2 }));
    let antrean: readonly ItemPersetujuan[] = [item()];
    render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => ok(antrean), putuskanMutasi })} />);
    const panel = await screen.findByRole("heading", { name: /Periksa mutasi MLN0712-91002/ });
    expect(panel).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText("Centang setelah mencocokkan dengan rekening koran.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(await screen.findByText("Pilih alasan menolak.")).toBeTruthy();
    expect(putuskanMutasi).not.toHaveBeenCalled();
    fireEvent.click(screen.getByLabelText(/Saya sudah mencocokkan rekening tujuan/));
    antrean = [];
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await waitFor(() => {
      expect(putuskanMutasi).toHaveBeenCalledWith(MUTASI, { status: "pending_approval", version: 1 }, true, true, null);
    });
    expect(await screen.findByText("Tidak ada yang menunggu persetujuan")).toBeTruthy();
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });

  test("keputusan Setujui memuat ulang hitungan tab Persetujuan Keuangan (TD-593)", async () => {
    let n = 0;
    const lulus = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
    const kb: KlienBeranda = {
      identitas: () => lulus({ items: [], hasMore: false }),
      perusahaan: () => lulus({ items: [], hasMore: false }),
      pemulihan: () => lulus({ items: [], hasMore: false }),
      persetujuan: () => (n += 1, lulus([])),
      ringkasanMutasi: () => lulus({ pending_count: 0, follow_up_count: 0, unallocated_idr: 0 }),
      ringkasanAntrean: () => lulus({ as_of: "2026-12-07T00:00:00Z", queues: [] }),
      keputusan: () => lulus({ total: 0, dates: [], daily_totals: [], series: [] }),
      invoiceTerlambat: () => lulus({ as_of_date: "2026-12-07", overdue_count: 0, overdue_total_idr: 0, items: [] }),
    };
    const putuskanMutasi = vi.fn(() => ok({ id: MUTASI, status: "effective" as const, version: 2 }));
    render(
      <PenyediaAntrean csrfToken="c" subPeran={["Keuangan"]} klien={kb}>
        <AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => ok([item()]), putuskanMutasi })} />
      </PenyediaAntrean>,
    );
    await screen.findByRole("heading", { name: /Periksa mutasi MLN0712-91002/ });
    const awal = n;
    fireEvent.click(screen.getByLabelText(/Saya sudah mencocokkan rekening tujuan/));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await waitFor(() => {
      expect(putuskanMutasi).toHaveBeenCalled();
      expect(n).toBeGreaterThan(awal);
    });
  });

  test("catatan sendiri tidak dapat diputuskan; alokasi lintas perusahaan ditandai", async () => {
    render(
      <AntreanPersetujuan
        csrfToken="c"
        klien={klien({
          persetujuan: () =>
            ok([
              item({ requested_by_me: true }),
              item({ kind: "payment_allocation", id: ALOK, amount_idr: 1_000_000, invoice_number: "IV-261120-Q2ZP5V", company_legal_name: "PT Lain", cross_company_acknowledged: true }),
            ]),
        })}
      />,
    );
    expect(await screen.findByRole("heading", { name: /Periksa alokasi Rp1\.000\.000/ })).toBeTruthy();
    expect(screen.getByText("Alokasi lintas perusahaan")).toBeTruthy();
    const daftar = screen.getByRole("list", { name: "Menunggu persetujuan" });
    fireEvent.click(within(daftar).getByRole("button", { name: /catatan Anda/ }));
    expect(screen.getByText("Catatan Anda")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
  });

  test("diputuskan orang lain lebih dulu (3005): pesan dan antrean dimuat ulang", async () => {
    const persetujuan = vi.fn(() => ok([item()]));
    render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan, putuskanMutasi: () => gagal(409, RC.konflikStatus) })} />);
    fireEvent.click(await screen.findByLabelText(/Saya sudah mencocokkan rekening tujuan/));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/sudah diputuskan orang lain/)).toBeTruthy();
    expect(persetujuan).toHaveBeenCalledTimes(2);
    // Tinjauan ulang wajib: centang rekening koran dikosongkan.
    expect(screen.getByLabelText<HTMLInputElement>(/Saya sudah mencocokkan rekening tujuan/).checked).toBe(false);
  });

  test("keputusan pembalik mengirim langkah yang ditinjau (BLOKIR-1)", async () => {
    const putuskanAlokasi = vi.fn(() => ok({ b2b_payment_allocation_id: ALOK, status: "reversed" as const, version: 4, invoice_status: "issued" as const }));
    render(
      <AntreanPersetujuan
        csrfToken="c"
        klien={klien({
          persetujuan: () => ok([item({ kind: "payment_allocation", id: ALOK, status: "reversal_pending", version: 3, invoice_number: "IV-261120-Q2ZP5V" })]),
          putuskanAlokasi,
        })}
      />,
    );
    fireEvent.click(await screen.findByLabelText(/Saya sudah memeriksa catatan ini/));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await waitFor(() => {
      expect(putuskanAlokasi).toHaveBeenCalledWith(ALOK, { status: "reversal_pending", version: 3 }, true, null);
    });
  });
});

// trace: TD-2501, TD-2620 (panel periksa antrean persetujuan turun di bawah daftar di ponsel: digulir dan fokus ke judul)
describe("panel periksa persetujuan di ponsel", () => {
  const item = (o: Partial<ItemPersetujuan> = {}): ItemPersetujuan => ({
    kind: "bank_statement_entry",
    id: MUTASI,
    status: "pending_approval",
    version: 1,
    bank_statement_entry_id: MUTASI,
    bank_reference: "MLN0712-91002",
    value_date: "2026-12-07",
    payer_name: "PT BUMI KARYA PERSADA",
    entry_amount_idr: 18_975_000,
    amount_idr: 18_975_000,
    requested_by_me: false,
    requested_at: "2026-12-07T02:12:00Z",
    ...o,
  });
  const dua = (): readonly ItemPersetujuan[] => [
    item(),
    item({ kind: "payment_allocation", id: ALOK, amount_idr: 1_000_000, invoice_number: "IV-261120-Q2ZP5V", company_legal_name: "CV Cahaya Mandiri Teknik" }),
  ];
  const butir = (nama: RegExp) => within(screen.getByRole("list", { name: "Menunggu persetujuan" })).getByRole("button", { name: nama });

  test("ketuk butir di ponsel: panel Periksa digulir ke layar dan fokus ke judulnya; pilihan otomatis saat dibuka tidak menggulir", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => ok(dua()) })} />);
      await screen.findByRole("heading", { level: 2, name: /Periksa mutasi MLN0712-91002/ });
      // Negatif: pilihan otomatis butir pertama tidak menggulir melewati daftar.
      expect(gulir).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(document.body);

      fireEvent.click(butir(/^Alokasi /));
      const judul = await screen.findByRole("heading", { level: 2, name: /Periksa alokasi Rp1\.000\.000/ });
      expect(gulir).toHaveBeenCalledTimes(1);
      expect(gulir.mock.contexts[0]).toBe(judul.parentElement);
      expect(gulir.mock.calls[0]).toEqual([{ block: "start", behavior: "smooth" }]);
      expect(document.activeElement).toBe(judul);
      expect(judul.getAttribute("tabindex")).toBe("-1");

      // Butir yang sama diketuk lagi (staf sudah menggulir kembali ke daftar): panel digulir lagi.
      fireEvent.click(butir(/^Alokasi /));
      await waitFor(() => {
        expect(gulir).toHaveBeenCalledTimes(2);
      });
    } finally {
      pulihkan();
    }
  });

  test("negatif: antrean gagal dimuat di ponsel: tanpa panel, tanpa gulir, fokus tidak berpindah", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => gagal(403, RC.tidakDiizinkan) })} />);
      expect(await screen.findByText("Antrean gagal dimuat")).toBeTruthy();
      expect(screen.queryByRole("heading", { level: 2, name: /^Periksa / })).toBeNull();
      expect(gulir).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(document.body);
    } finally {
      pulihkan();
    }
  });

  test("negatif: setelah keputusan di ponsel, butir berikutnya yang terpilih otomatis tidak menggulir", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    let antrean = dua();
    const putuskanMutasi = vi.fn(() => ok({ id: MUTASI, status: "effective" as const, version: 2 }));
    try {
      render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => ok(antrean), putuskanMutasi })} />);
      fireEvent.click(await screen.findByRole("button", { name: /^Mutasi MLN0712-91002/ }));
      await waitFor(() => {
        expect(gulir).toHaveBeenCalledTimes(1);
      });
      fireEvent.click(screen.getByLabelText(/Saya sudah mencocokkan rekening tujuan/));
      antrean = antrean.slice(1);
      fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
      expect(await screen.findByRole("heading", { level: 2, name: /Periksa alokasi Rp1\.000\.000/ })).toBeTruthy();
      expect(screen.getByText("Keputusan tersimpan")).toBeTruthy();
      expect(gulir).toHaveBeenCalledTimes(1);
    } finally {
      pulihkan();
    }
  });

  test("negatif: desktop tidak berubah: ketuk butir tanpa gulir dan tanpa pindah fokus", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: false });
    try {
      render(<AntreanPersetujuan csrfToken="c" klien={klien({ persetujuan: () => ok(dua()) })} />);
      await screen.findByRole("heading", { level: 2, name: /Periksa mutasi/ });
      const tombol = butir(/^Alokasi /);
      tombol.focus();
      fireEvent.click(tombol);
      const judul = await screen.findByRole("heading", { level: 2, name: /Periksa alokasi Rp1\.000\.000/ });
      expect(gulir).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(tombol);
      expect(judul.hasAttribute("tabindex")).toBe(false);
    } finally {
      pulihkan();
    }
  });
});

// trace: TD-1501 (tabel mutasi bank di ponsel 390 px, varian aksi-bawah)
describe("tabel mutasi bank di ponsel", () => {
  test("Referensi bank, Status, dan Aksi tetap; nominal, valuta, pengirim, dan alokasi berlabel di bawah referensi", async () => {
    const daftar = vi.fn(() =>
      ok({ items: [mutasi({ allocated_idr: 1_000_000, unallocated_idr: 2_090_000 }), mutasi({ bank_statement_entry_id: ALOK, status: "pending_approval" })], hasMore: false, nextCursor: null }),
    );
    render(<DaftarMutasi csrfToken="c" klien={klien({ daftar, ringkasan: () => gagal(503, "x") })} />);
    const tabel = await screen.findByRole("table", { name: "Mutasi bank" });
    periksaTabelRingkas(tabel, {
      tetap: ["Referensi bank", "Status", "Aksi"],
      sembunyi: ["Tanggal valuta", "Pengirim", "Nominal", "Alokasi"],
      label: ["Nominal", "Valuta", "Pengirim", "Alokasi"],
      aksiBawah: true,
    });
    const [berlaku, menunggu] = [...tabel.querySelectorAll("tbody tr")];
    expect(berlaku?.querySelector(".rs-ringkas-ponsel")?.textContent).toMatch(/Alokasi32% · sisa Rp2\.090\.000/);
    expect(berlaku?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("CV CAHAYA MANDIRI (rek. •••• 0918)");
    expect(menunggu?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("AlokasiSetelah disetujui");
  });
});

// trace: TD-1700 (tabel detail dan isian Back Office di ponsel 390 px)
describe("tabel detail mutasi dan isian alokasi di ponsel", () => {
  test("isian alokasi: Pilih, Invoice, dan Nominal tetap; total, dibayar, sisa berlabel; isian berlabel tampak", async () => {
    render(
      <FormAlokasi
        csrfToken="c"
        entryId={MUTASI}
        klien={klien({ detail: () => ok(detail()), invoiceTerbuka: () => ok([invoice(), invoice({ b2b_invoice_id: INV_B, invoice_number: "IV-261120-Q2ZP5V" })]) })}
      />,
    );
    fireEvent.click(await screen.findByLabelText("Pilih IV-261203-H8NX2D"));
    const tabel = screen.getByRole("table", { name: "Invoice yang dapat dialokasikan" });
    expect(tabel.classList.contains("bo-tabel-isian--pilih")).toBe(true);
    periksaTabelRingkas(tabel, {
      tetap: ["Pilih", "Invoice", "Nominal dialokasikan"],
      sembunyi: ["Total", "Sudah dibayar", "Sisa tagihan"],
      label: ["Total", "Sudah dibayar", "Sisa tagihan"],
      aksiBawah: true,
    });
    const [dipilih, belum] = [...tabel.querySelectorAll("tbody tr")];
    expect(dipilih?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("Sisa tagihanRp2.590.000");
    // Label tampak ponsel terhubung ke isian dan termuat di awal nama aksesibelnya (WCAG 2.5.3).
    const isian = screen.getByLabelText<HTMLInputElement>("Nominal untuk IV-261203-H8NX2D");
    const label = dipilih?.querySelector<HTMLLabelElement>("label.bo-label-ponsel");
    expect(label?.htmlFor).toBe(isian.id);
    expect(isian.getAttribute("aria-label")?.startsWith(label?.textContent.trim() ?? "-")).toBe(true);
    // Negatif: baris belum dicentang tidak punya isian maupun label isian.
    expect(belum?.querySelector("input[inputmode]")).toBeNull();
    expect(belum?.querySelector("label.bo-label-ponsel")).toBeNull();
    expect(belum?.querySelector(".rs-sel-aksi")?.textContent).toBe("Centang untuk mengisi");
    expect(await pelanggaranA11y(document.body)).toEqual([]);
  });

  test("alokasi di detail mutasi (panel sempit): varian aksi-bawah; Invoice dan Status sebaris, nominal berlabel, tombol satu baris penuh", async () => {
    render(
      <DetailMutasi
        csrfToken="c"
        entryId={MUTASI}
        klien={klien({ detail: () => ok(detail(mutasi(), [alokasi(), alokasi({ b2b_payment_allocation_id: INV_B, status: "pending_approval" })])) })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: "Alokasi mutasi" });
    periksaTabelRingkas(tabel, { tetap: ["Invoice", "Status", "Aksi"], sembunyi: ["Nominal"], label: ["Nominal"], aksiBawah: true });
    const [berlaku, menunggu] = [...tabel.querySelectorAll("tbody tr")];
    expect(berlaku?.querySelector(".rs-ringkas-ponsel")?.textContent).toBe("NominalRp2.590.000");
    const tombol = within(berlaku as HTMLElement).getByRole("button", { name: "Balik alokasi ke IV-261203-H8NX2D" });
    expect(tombol.closest("td")?.classList.contains("rs-sel-aksi")).toBe(true);
    // Negatif: alokasi yang belum berlaku tidak menawarkan tombol; sel aksinya ("-") disembunyikan di ponsel.
    expect(within(menunggu as HTMLElement).queryByRole("button")).toBeNull();
    expect(menunggu?.querySelector(".rs-sel-aksi")?.classList.contains("rs-kol-lebar")).toBe(true);
  });
});
