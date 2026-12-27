import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  galatPenyelesaian,
  type Catatan,
  type DetailCatatan,
  type DetailPenutupan as Detail,
  type Hasil,
  type Kasus,
  type KlienPenyelesaian,
  type Penutupan,
} from "../../lib/penyelesaian/klien.ts";
import { awalCatatan, labelJenisKasus, periksaTeks, saranJenisKasus } from "../../lib/penyelesaian/model.ts";
import { DaftarPenutupan } from "./DaftarPenutupan.tsx";
import { DaftarPenyelesaian, tautanCatat } from "./DaftarPenyelesaian.tsx";
import { DetailCatatanPenyelesaian } from "./DetailCatatanPenyelesaian.tsx";
import { DetailPenutupan } from "./DetailPenutupan.tsx";
import { FormCatatPenyelesaian } from "./FormCatatPenyelesaian.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

const router = { push: vi.fn(), refresh: vi.fn() };
vi.mock("next/navigation", () => ({ usePathname: () => "/penyelesaian-kasus", useRouter: () => router }));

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

const KASUS = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b01";
const CATATAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b02";
const TUTUP = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b03";
const PESANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b04";

const kasus = (o: Partial<Kasus> = {}): Kasus => ({
  id: KASUS,
  received_at: "2026-12-15T03:00:00Z",
  amount_idr: 1_100_000,
  assessment: "duplicate_after_capture",
  invoice_number: "IV-261215-K7Q2PZ",
  company_legal_name: "PT Contoh Sintetis",
  noted: false,
  ...o,
});

const catatan = (o: Partial<Catatan> = {}): Catatan => ({
  id: CATATAN,
  created_at: "2026-12-15T04:00:00Z",
  created_by_me: false,
  case_kind: "duplicate_payment",
  invoice_number: "IV-261215-K7Q2PZ",
  company_legal_name: "PT Contoh Sintetis",
  amount_idr: 1_100_000,
  counterparty_kind: "company",
  status: "pending_approval",
  decided_at: null,
  decided_by_me: false,
  reverses_id: null,
  reversal: null,
  ...o,
});

const penutupan = (o: Partial<Penutupan> = {}): Penutupan => ({
  id: TUTUP,
  created_at: "2026-12-15T05:00:00Z",
  requested_by_me: false,
  corporate_order_id: PESANAN,
  invoice_number: "IV-261215-K7Q2PZ",
  company_legal_name: "PT Contoh Sintetis",
  from_status: "scheduled",
  order_status: "scheduled",
  status: "pending_approval",
  decided_at: null,
  decided_by_me: false,
  manual_settlement_note_id: null,
  ...o,
});

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });

function klienUji(o: Partial<KlienPenyelesaian> = {}): KlienPenyelesaian {
  return {
    kasus: vi.fn(() => ok<readonly Kasus[]>([kasus(), kasus({ id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b09", noted: true })])),
    daftarCatatan: vi.fn(() => ok<readonly Catatan[]>([catatan()])),
    detailCatatan: vi.fn(() => ok<DetailCatatan>({ note: catatan(), summary: "Dana kedua dikembalikan ke rekening perusahaan." })),
    catat: vi.fn(() => ok({ id: CATATAN, status: "pending_approval" as const })),
    balik: vi.fn(() => ok({ id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b05", status: "pending_approval" as const })),
    putuskanCatatan: vi.fn(() => ok({ id: CATATAN, status: "approved" as const })),
    bukaBukti: vi.fn(() => ok({ url: "https://storage.contoh.test/bukti" })),
    daftarPenutupan: vi.fn(() => ok<readonly Penutupan[]>([penutupan()])),
    detailPenutupan: vi.fn(() => ok<Detail>({ closure: penutupan(), reason: "Klinik tidak dapat melaksanakan; disepakati tanpa refund." })),
    ajukanPenutupan: vi.fn(() => ok({ id: TUTUP, status: "pending_approval" as const, order_status: "scheduled" as const })),
    putuskanPenutupan: vi.fn(() => ok({ id: TUTUP, status: "approved" as const, order_status: "closed_manually" as const })),
    ...o,
  };
}

describe("model penyelesaian (US-1925)", () => {
  // trace: US-1925 AC1, AC7
  test("teks bebas wajib dan paling banyak 1.000 karakter", () => {
    expect(periksaTeks("  ", "Wajib.")).toBe("Wajib.");
    expect(periksaTeks("a".repeat(1000), "Wajib.")).toBeNull();
    expect(periksaTeks("a".repeat(1001), "Wajib.")).toBe("Maksimal 1000 karakter.");
  });

  test("isian awal dari antrean hanya dengan ID kasus sah; nilai lain dibuang", () => {
    expect(awalCatatan({ kasus: KASUS, invoice: "IV-261215-K7Q2PZ", nominal: "1100000", sebab: "after_cancellation" })).toEqual({
      kasus: KASUS,
      invoice: "IV-261215-K7Q2PZ",
      nominal: 1_100_000,
      sebab: "after_cancellation",
    });
    expect(awalCatatan({ kasus: "bukan-uuid", invoice: "IV-1" })).toEqual({ kasus: null, invoice: null, nominal: null, sebab: null });
    expect(awalCatatan({ kasus: KASUS, invoice: "<script>", nominal: "-5", sebab: "toString" })).toEqual({ kasus: KASUS, invoice: null, nominal: null, sebab: null });
    expect(saranJenisKasus("duplicate_after_capture")).toBe("duplicate_payment");
    expect(labelJenisKasus("lain")).toBe("Jenis belum diketahui");
    expect(tautanCatat(kasus())).toBe(`/penyelesaian-kasus/catat?kasus=${KASUS}&invoice=IV-261215-K7Q2PZ&nominal=1100000&sebab=duplicate_after_capture`);
  });

  // trace: US-1925 AC2, AC7, AC8
  test("pesan galat per kode (3147, 3156, 3157), bukan isi respons mentah", () => {
    expect(galatPenyelesaian(409, amplopGalat(RC.pemisahanTugasPembayaran)).pesan).toContain("Minta Keuangan lain");
    expect(galatPenyelesaian(409, amplopGalat(RC.penutupanTidakDiizinkan)).pesan).toContain("tidak dapat ditutup manual");
    expect(galatPenyelesaian(409, amplopGalat(RC.penutupanMenunggu)).pesan).toContain("menunggu persetujuan");
    expect(galatPenyelesaian(403, null).pesan).toBe("Menu ini hanya untuk sub-peran Keuangan.");
  });
});

describe("layar penyelesaian kasus", () => {
  // trace: US-1925 AC1
  test("antrean hanya menampilkan kasus yang belum dicatat, dengan tautan catat terisi", async () => {
    const { container } = render(<DaftarPenyelesaian csrfToken="t" klien={klienUji()} />);
    const tautan = await screen.findByRole("link", { name: "Catat penyelesaian IV-261215-K7Q2PZ" });
    expect(tautan.getAttribute("href")).toBe(tautanCatat(kasus()));
    expect(screen.getAllByRole("link", { name: /^Catat penyelesaian IV-/ })).toHaveLength(1);
    // Sebab di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(await screen.findAllByText("Dana kedua untuk invoice Lunas")).toHaveLength(2);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1925 AC1, AC7
  test("formulir menolak isian kosong tanpa memanggil API", async () => {
    const catat = vi.fn(() => ok({ id: CATATAN, status: "pending_approval" as const }));
    const { container } = render(<FormCatatPenyelesaian csrfToken="t" awal={{ kasus: null, invoice: null, nominal: null, sebab: null }} klien={klienUji({ catat })} />);
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(await screen.findByText("Pilih jenis kasus.")).toBeTruthy();
    expect(screen.getByText("Tulis ringkasan penyelesaian di luar aplikasi.")).toBeTruthy();
    expect(catat).not.toHaveBeenCalled();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1925 AC2
  test("pencatat tidak melihat tombol keputusan untuk catatannya sendiri", async () => {
    const api = klienUji({ detailCatatan: vi.fn(() => ok<DetailCatatan>({ note: catatan({ created_by_me: true }), summary: "Ringkasan." })) });
    render(<DetailCatatanPenyelesaian csrfToken="t" noteId={CATATAN} baru={false} klien={api} />);
    expect(await screen.findByText("Anda yang mencatat ini, jadi persetujuannya oleh Keuangan lain.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
  });

  // trace: US-1925 AC2, AC3
  test("Keuangan lain menyetujui catatan", async () => {
    const putuskanCatatan = vi.fn(() => ok({ id: CATATAN, status: "approved" as const }));
    const { container } = render(<DetailCatatanPenyelesaian csrfToken="t" noteId={CATATAN} baru={false} klien={klienUji({ putuskanCatatan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Setujui" }));
    await waitFor(() => { expect(putuskanCatatan).toHaveBeenCalledWith(CATATAN, true); });
    expect(await screen.findByText("Catatan disetujui dan berlaku.")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1925 AC4
  test("catatan Disetujui dikoreksi lewat pembalik yang wajib beralasan dan berbukti", async () => {
    const balik = vi.fn(() => ok({ id: CATATAN, status: "pending_approval" as const }));
    const api = klienUji({ balik, detailCatatan: vi.fn(() => ok<DetailCatatan>({ note: catatan({ status: "approved" }), summary: "Ringkasan." })) });
    render(<DetailCatatanPenyelesaian csrfToken="t" noteId={CATATAN} baru={false} klien={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Buat catatan pembalik" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan pembalik" }));
    expect(await screen.findByText("Tulis alasan koreksi.")).toBeTruthy();
    expect(balik).not.toHaveBeenCalled();
  });
});

describe("layar penutupan manual", () => {
  // trace: US-1925 AC5, AC8
  test("pengajuan ganda ditolak server (3157) dan pesannya tampil", async () => {
    const gagal = galatPenyelesaian(409, amplopGalat(RC.penutupanMenunggu));
    const ajukanPenutupan = vi.fn(() => Promise.resolve(gagal));
    const { container } = render(<DaftarPenutupan csrfToken="t" klien={klienUji({ ajukanPenutupan })} />);
    fireEvent.click(screen.getByRole("button", { name: "Ajukan untuk persetujuan" }));
    expect(await screen.findByText("Isi nomor invoice pesanan yang ditutup.")).toBeTruthy();
    expect(ajukanPenutupan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Nomor invoice"), { target: { value: "IV-261215-K7Q2PZ" } });
    fireEvent.change(screen.getByLabelText("Alasan penutupan"), { target: { value: "Klinik tidak dapat melaksanakan." } });
    fireEvent.click(screen.getByRole("button", { name: "Ajukan untuk persetujuan" }));
    expect(await screen.findByText("Sudah ada pengajuan")).toBeTruthy();
    expect(ajukanPenutupan).toHaveBeenCalledWith({ invoice_number: "IV-261215-K7Q2PZ", reason: "Klinik tidak dapat melaksanakan.", manual_settlement_note_id: null });
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1925 AC5, TD-2505 (invoice tidak ada dijawab 422 per isian, bukan 404)
  test("nomor invoice tidak ditemukan: pesan server tampil di isian Nomor invoice", async () => {
    const gagal = galatPenyelesaian(
      422,
      amplopGalat(RC.dataTidakValid, [{ field: "invoice_number", code: "not_found", message: "Nomor invoice tidak ditemukan" }], "Data tidak valid"),
    );
    const ajukanPenutupan = vi.fn(() => Promise.resolve(gagal));
    const { container } = render(<DaftarPenutupan csrfToken="t" klien={klienUji({ ajukanPenutupan })} />);
    fireEvent.change(screen.getByLabelText("Nomor invoice"), { target: { value: "IV-000000-TIDAKADA" } });
    fireEvent.change(screen.getByLabelText("Alasan penutupan"), { target: { value: "Klinik tidak dapat melaksanakan." } });
    fireEvent.click(screen.getByRole("button", { name: "Ajukan untuk persetujuan" }));
    expect(await screen.findByText("Pengajuan belum terkirim")).toBeTruthy();
    const isian = screen.getByLabelText("Nomor invoice");
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByText("Nomor invoice tidak ditemukan")).toBeTruthy();
    expect(screen.queryByText(/Periksa nomornya/)).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1925 AC6, AC8
  test("status pesanan berubah sejak diajukan: setuju dinonaktifkan", async () => {
    const api = klienUji({
      detailPenutupan: vi.fn(() => ok<Detail>({ closure: penutupan({ order_status: "completed" }), reason: "Alasan." })),
    });
    render(<DetailPenutupan csrfToken="t" closureId={TUTUP} baru={false} klien={api} />);
    expect(await screen.findByText("Status pesanan sudah berubah")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setujui dan tutup pesanan" }).disabled).toBe(true);
  });

  // trace: US-1925 AC6
  test("Keuangan lain menyetujui: pesanan Ditutup manual", async () => {
    const putuskanPenutupan = vi.fn(() => ok({ id: TUTUP, status: "approved" as const, order_status: "closed_manually" as const }));
    const { container } = render(<DetailPenutupan csrfToken="t" closureId={TUTUP} baru={false} klien={klienUji({ putuskanPenutupan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Setujui dan tutup pesanan" }));
    await waitFor(() => { expect(putuskanPenutupan).toHaveBeenCalledWith(TUTUP, true); });
    expect(await screen.findByText(/Pesanan ditutup manual/)).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});

// trace: TD-1542 (tabel penyelesaian kasus dan penutupan manual di ponsel 390 px, pola tabel ringkas KEPUTUSAN-2621)
describe("tabel penyelesaian dan penutupan di ponsel", () => {
  test("kasus belum dicatat: Invoice dan Catat tetap; nominal, waktu diterima, dan sebab berlabel", async () => {
    render(<DaftarPenyelesaian csrfToken="t" klien={klienUji()} />);
    const tabel = await screen.findByRole("table", { name: "Kasus belum dicatat" });
    periksaTabelRingkas(tabel, {
      tetap: ["Invoice", "Aksi"],
      sembunyi: ["Diterima", "Sebab", "Nominal"],
      label: ["Nominal", "Diterima", "Sebab"],
    });
    expect(tabel.querySelector(".rs-ringkas-ponsel")?.textContent).toMatch(/NominalRp1\.100\.000/);
  });

  test("catatan penyelesaian: Jenis kasus, Status, dan Lihat tetap; invoice, nominal, pihak, dan waktu dicatat berlabel", async () => {
    render(<DaftarPenyelesaian csrfToken="t" klien={klienUji({ daftarCatatan: vi.fn(() => ok<readonly Catatan[]>([catatan(), catatan({ id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b0a", invoice_number: null, company_legal_name: null })])) })} />);
    const tabel = await screen.findByRole("table", { name: "Catatan penyelesaian" });
    periksaTabelRingkas(tabel, {
      tetap: ["Jenis kasus", "Status", "Aksi"],
      sembunyi: ["Dicatat", "Invoice", "Pihak terkait", "Nominal"],
      label: ["Invoice", "Nominal", "Pihak", "Dicatat"],
    });
    const [pertama, kedua] = [...tabel.querySelectorAll("tbody tr")];
    expect(pertama?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("InvoiceIV-261215-K7Q2PZ · PT Contoh Sintetis");
    expect(kedua?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("InvoiceTanpa invoice");
  });

  // trace: TD-2540
  test("pengajuan penutupan: Invoice, Pengajuan, dan Lihat tetap; status pesanan dan waktu diajukan berlabel", async () => {
    const { container } = render(<DaftarPenutupan csrfToken="t" klien={klienUji()} />);
    const tabel = await screen.findByRole("table", { name: "Pengajuan penutupan" });
    periksaTabelRingkas(tabel, {
      tetap: ["Invoice", "Pengajuan", "Aksi"],
      sembunyi: ["Diajukan", "Status pesanan"],
      label: ["Status pesanan", "Diajukan"],
      aksiBawah: true,
    });
    expect(tabel.querySelector(".rs-ringkas-ponsel")?.textContent).toMatch(/Status pesanan.?Terjadwal/);
    // TD-2540: pola ponsel sama dengan daftar rekonsiliasi: status kanan atas, "Lihat ›" tepat di bawahnya.
    expect(tabel.classList.contains("bo-tabel--lihat-kanan")).toBe(true);
    const baris = tabel.querySelector("tbody tr");
    expect(baris?.querySelector(":scope > .rs-sel-status .rs-badge")).toBeTruthy();
    expect(baris?.querySelector(":scope > .rs-sel-aksi a.bo-tautan-baris")?.textContent).toBe("Lihat");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
