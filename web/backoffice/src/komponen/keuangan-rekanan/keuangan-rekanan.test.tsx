import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienKeuanganRekanan,
  galatKeuangan,
  type Gagal,
  type Hasil,
  type KeuanganRekanan,
  type KlienKeuanganRekanan,
  type PengaturanPajak as DataPajak,
  type Rekening,
  type RingkasanRekanan,
  type TarifPembayaran,
} from "../../lib/keuangan-rekanan/klien.ts";
import {
  berlakuMulaiKeIso,
  bpKePersen,
  contohBiaya,
  idSettlementSah,
  kodeBankSah,
  kodeMetode,
  bolehBiayaRekanan,
  labelBiayaRekanan,
  labelMargin,
  namaSama,
  nominalRupiah,
  nomorRekeningSah,
  npwpSah,
  persenKeBp,
  persenMarginKeBp,
  ringkasTarif,
} from "../../lib/keuangan-rekanan/model.ts";
import { BiayaPembayaran } from "./BiayaPembayaran.tsx";
import { DaftarKeuanganRekanan } from "./DaftarKeuanganRekanan.tsx";
import { DetailKeuanganRekanan } from "./DetailKeuanganRekanan.tsx";
import { PengaturanPajak } from "./PengaturanPajak.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/rekanan-keuangan", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const REKANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c01";
const REK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c02";
const LAMPAU = "2026-12-01T03:00:00Z";

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });
const gagal = (status: number, kode: string | null, isian: Gagal["isian"] = []): Promise<Gagal> =>
  Promise.resolve({ ok: false, status, kode, pesan: galatKeuangan(status, kode === null ? null : amplopGalat(kode)).pesan, isian });

const rekening = (o: Partial<Rekening> = {}): Rekening => ({
  settlement_account_id: REK,
  status: "pending_approval",
  bank_name: "Bank Contoh",
  account_holder_name: "PT Klinik Sehat Sentosa",
  account_last4: "4567",
  settlement_id: "SETTLE-0001",
  entered_at: LAMPAU,
  entered_by_me: false,
  decided_at: null,
  reason_code: null,
  holder_mismatch_reason: null,
  ...o,
});

const detail = (o: Partial<KeuanganRekanan> = {}): KeuanganRekanan => ({
  partner_id: REKANAN,
  display_name: "Klinik Sehat Sentosa",
  legal_name: "PT Klinik Sehat Sentosa",
  partner_type: "clinic",
  lifecycle_status: "active",
  settlement_accounts: [],
  corporate_agreements: [],
  tax_profiles: [],
  margin_rules: [],
  default_margin_percent_bp: 500,
  partner_fee_rules: [],
  ...o,
});

function klien(o: Partial<KlienKeuanganRekanan> = {}): KlienKeuanganRekanan {
  const tolak = () => gagal(500, null);
  return {
    daftar: () => ok([]),
    detail: () => ok(detail()),
    masukkanRekening: tolak,
    bukaDokumen: tolak,
    putuskan: tolak,
    tandaiPerjanjian: tolak,
    aturMargin: tolak,
    aturBiayaRekanan: tolak,
    profilPajakKlinik: tolak,
    pengaturanPajak: tolak,
    profilPajakRuangSehat: tolak,
    perlakuanBiaya: tolak,
    tarifPembayaran: tolak,
    simpanTarifPembayaran: tolak,
    ...o,
  };
}

describe("model keuangan rekanan", () => {
  test("validasi sama dengan server; berlaku mulai dibaca WIB", () => {
    expect(nomorRekeningSah("1234-5678 90")).toBe(true);
    expect(nomorRekeningSah("1234")).toBe(false);
    expect(nomorRekeningSah("12a45")).toBe(false);
    expect(idSettlementSah("SETTLE.01:a-b_c")).toBe(true);
    expect(idSettlementSah("dengan spasi")).toBe(false);
    expect(npwpSah("01.234.567.8-901.2345")).toBe(true);
    expect(npwpSah("12345")).toBe(false);
    expect(namaSama("pt. klinik  sehat", "PT Klinik Sehat")).toBe(true);
    expect(namaSama("Yayasan Klinik Sehat", "PT Klinik Sehat")).toBe(false);
    expect(berlakuMulaiKeIso("")).toBeNull();
    expect(berlakuMulaiKeIso("2027-01-01T08:30")).toBe("2027-01-01T08:30:00+07:00");
    expect(berlakuMulaiKeIso("01/01/2027")).toBeUndefined();
  });

  test("klien memanggil BFF dengan CSRF dan memetakan 3154/3158 ke pesan terkendali", async () => {
    const f = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      expect(r.headers.get("x-csrf-token")).toBe("t");
      if (new URL(r.url).pathname.endsWith("/decision")) return Promise.resolve(Response.json(amplopGalat(RC.rekeningSettlementPemasukMemutuskan), { status: 409 }));
      return Promise.resolve(Response.json(amplop({ items: [] }), { status: 200 }));
    });
    const k = buatKlienKeuanganRekanan("t", { basis: "http://bff.test/bff", fetch: f });
    expect(await k.daftar()).toEqual({ ok: true, data: [] });
    const h = await k.putuskan(REK, { setuju: true, diverifikasiDoku: true, alasanNamaBerbeda: null });
    expect(h.ok).toBe(false);
    if (!h.ok) {
      expect(h.kode).toBe(RC.rekeningSettlementPemasukMemutuskan);
      expect(h.pesan).toMatch(/Verifikator lain/);
    }
    expect(galatKeuangan(409, amplopGalat(RC.idSettlementDipakai)).pesan).toMatch(/klinik lain/);
  });
});

describe("DaftarKeuanganRekanan", () => {
  test("daftar menampilkan rekening 4 digit, menunggu persetujuan, perjanjian, dan PKP; pencarian menyaring", async () => {
    const item: RingkasanRekanan[] = [
      {
        partner_id: REKANAN,
        display_name: "Klinik Sehat Sentosa",
        legal_name: "PT Klinik Sehat Sentosa",
        partner_type: "clinic",
        city_name: "Jakarta Selatan",
        lifecycle_status: "active",
        active_bank_name: "Bank Contoh",
        active_account_last4: "4567",
        has_pending_account: true,
        agreement_in_effect: true,
        is_pkp: null,
      },
      {
        partner_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c09",
        display_name: "Lab Prima",
        legal_name: "PT Lab Prima",
        partner_type: "lab",
        city_name: "Bandung",
        lifecycle_status: "active",
        active_bank_name: null,
        active_account_last4: null,
        has_pending_account: false,
        agreement_in_effect: null,
        is_pkp: false,
      },
    ];
    const { container } = render(<DaftarKeuanganRekanan csrfToken="c" klien={klien({ daftar: () => ok(item) })} />);
    const tabel = await screen.findByRole("table", { name: "Keuangan rekanan" });
    expect(within(tabel).getByText("Bank Contoh •••• 4567")).toBeTruthy();
    expect(within(tabel).getByText("Menunggu persetujuan")).toBeTruthy();
    expect(within(tabel).getByText("Profil pajak belum diisi")).toBeTruthy();
    expect(within(tabel).getByText("Belum ada rekening Aktif")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(screen.getByLabelText("Cari nama rekanan atau kota"), { target: { value: "bandung" } });
    expect(within(tabel).queryByText("Klinik Sehat Sentosa")).toBeNull();
    expect(within(tabel).getByText("Lab Prima")).toBeTruthy();
  });

  test("negatif: 403 menampilkan pesan peran, tanpa tabel", async () => {
    render(<DaftarKeuanganRekanan csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />);
    expect(await screen.findByText(/hanya untuk sub-peran Keuangan atau Verifikator/)).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("DetailKeuanganRekanan", () => {
  test("Keuangan memasukkan rekening dengan dokumen; validasi lokal tanpa memanggil server", async () => {
    const masukkan = vi.fn(() => ok({ settlement_account_id: REK }));
    const { container } = render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ masukkanRekening: masukkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Masukkan rekening settlement/ }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(screen.getByText("Isi nama bank.")).toBeTruthy();
    expect(screen.getByText(/Pilih dokumen kepemilikan/)).toBeTruthy();
    expect(masukkan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Nama bank"), { target: { value: "Bank Contoh" } });
    fireEvent.change(screen.getByLabelText("Nomor rekening"), { target: { value: "0001-2345 67" } });
    fireEvent.change(screen.getByLabelText("ID settlement DOKU"), { target: { value: "SETTLE-0001" } });
    const berkas = new File(["%PDF-1.4"], "buku.pdf", { type: "application/pdf" });
    fireEvent.change(screen.getByLabelText("Dokumen kepemilikan rekening"), { target: { files: [berkas] } });
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    await waitFor(() => {
      expect(masukkan).toHaveBeenCalledWith(
        REKANAN,
        { bank_name: "Bank Contoh", account_holder_name: "PT Klinik Sehat Sentosa", account_number: "0001234567", settlement_id: "SETTLE-0001" },
        berkas,
      );
    });
    expect(await screen.findByText(/menunggu persetujuan Verifikator/)).toBeTruthy();
  });

  test("negatif: ID settlement dipakai klinik lain (3158) ditandai di isiannya", async () => {
    render(
      <DetailKeuanganRekanan
        csrfToken="c"
        partnerId={REKANAN}
        subPeran={["Keuangan"]}
        klien={klien({ masukkanRekening: () => gagal(409, RC.idSettlementDipakai) })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Masukkan rekening settlement/ }));
    fireEvent.change(screen.getByLabelText("Nama bank"), { target: { value: "Bank Contoh" } });
    fireEvent.change(screen.getByLabelText("Nomor rekening"), { target: { value: "000123456" } });
    fireEvent.change(screen.getByLabelText("ID settlement DOKU"), { target: { value: "SETTLE-0001" } });
    fireEvent.change(screen.getByLabelText("Dokumen kepemilikan rekening"), { target: { files: [new File(["x"], "a.png", { type: "image/png" })] } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }));
    expect(await screen.findByText("ID settlement ini sudah dipakai rekening Aktif klinik lain.")).toBeTruthy();
    expect(screen.queryByText("Rekening belum tersimpan")).toBeNull();
    expect(screen.getByLabelText("ID settlement DOKU").getAttribute("aria-invalid")).toBe("true");
  });

  test("Verifikator: nama pemilik berbeda wajib alasan dan centang DOKU; tolak wajib alasan", async () => {
    const putuskan = vi.fn(() => ok({ status: "active" }));
    const d = detail({ settlement_accounts: [rekening({ account_holder_name: "Yayasan Sehat" })] });
    const { container } = render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Verifikator"]} klien={klien({ detail: () => ok(d), putuskan })} />);
    expect(await screen.findByText("Nama pemilik berbeda dari nama badan klinik")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Masukkan rekening settlement/ })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Setujui rekening" }));
    expect(screen.getByText(/Pastikan status rekening Verified/)).toBeTruthy();
    expect(screen.getByText(/Tulis alasan menyetujui/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tolak rekening" }));
    expect(screen.getByText("Pilih alasan penolakan.")).toBeTruthy();
    expect(putuskan).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("checkbox", { name: /status rekening Verified, 4 digit terakhir 4567/ }));
    fireEvent.change(screen.getByLabelText("Alasan menyetujui nama pemilik yang berbeda"), { target: { value: "Rekening yayasan pengelola" } });
    fireEvent.click(screen.getByRole("button", { name: "Setujui rekening" }));
    await waitFor(() => {
      expect(putuskan).toHaveBeenCalledWith(REK, { setuju: true, diverifikasiDoku: true, alasanNamaBerbeda: "Rekening yayasan pengelola" });
    });
  });

  test("negatif: pemasuk yang juga Verifikator tidak melihat tombol keputusan", async () => {
    const d = detail({ settlement_accounts: [rekening({ entered_by_me: true })] });
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan", "Verifikator"]} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByText("Rekening ini Anda masukkan sendiri")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui rekening" })).toBeNull();
    expect(screen.getByText("Menunggu persetujuan Verifikator")).toBeTruthy();
  });

  test("profil pajak klinik: PKP wajib NPWP 16 angka; tersimpan memuat ulang", async () => {
    const simpan = vi.fn(() => ok({}));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ profilPajakKlinik: simpan })} />);
    await screen.findByText("Profil pajak belum diisi.");
    fireEvent.click(screen.getByRole("checkbox", { name: "Pengusaha Kena Pajak (PKP)" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan profil pajak" }));
    expect(screen.getByText("NPWP wajib 16 angka untuk Pengusaha Kena Pajak.")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("NPWP"), { target: { value: "01.234.567.8-901.2345" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan profil pajak" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith(REKANAN, true, "0123456789012345", null);
    });
  });
});

describe("margin rekanan (US-809)", () => {
  // trace: US-809 AC1 (persen 0-100 dengan dua desimal, nominal Rp0 ke atas)
  test("model: persen ke basis poin, nominal Rupiah, dan label", () => {
    expect(persenMarginKeBp("15")).toBe(1500);
    expect(persenMarginKeBp("12,5")).toBe(1250);
    expect(persenMarginKeBp("0")).toBe(0);
    expect(persenMarginKeBp("100")).toBe(10_000);
    for (const salah of ["100,01", "-1", "abc", "1,234", ""]) expect(persenMarginKeBp(salah)).toBeNull();
    expect(nominalRupiah("25.000")).toBe(25_000);
    expect(nominalRupiah("0")).toBe(0);
    for (const salah of ["-5", "1,5", "1000000000000", ""]) expect(nominalRupiah(salah)).toBeNull();
    expect(labelMargin({ margin_type: "percent", percent_bp: 1250 })).toBe("12,5% dari harga rekanan");
    expect(labelMargin({ margin_type: "fixed", fixed_idr: 25_000 })).toBe("Rp25.000 per peserta");
  });

  // trace: US-809 AC1, KEPUTUSAN-1310 (tanpa margin khusus memakai default)
  test("riwayat: mendatang, berlaku, tergantikan; tanpa margin khusus menampilkan default", async () => {
    const d = detail({
      margin_rules: [
        { margin_rule_id: "m3", margin_type: "percent", percent_bp: 0, fixed_idr: null, effective_from: "2090-01-01T00:00:00Z", state: "scheduled" },
        { margin_rule_id: "m2", margin_type: "fixed", percent_bp: null, fixed_idr: 25_000, effective_from: LAMPAU, state: "in_effect" },
        { margin_rule_id: "m1", margin_type: "percent", percent_bp: 1500, fixed_idr: null, effective_from: "2026-11-01T03:00:00Z", state: "superseded" },
      ],
    });
    const { container } = render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Verifikator"]} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByText("Rp25.000 per peserta")).toBeTruthy();
    expect(screen.getByText("0% dari harga rekanan")).toBeTruthy();
    expect(screen.getByText("15% dari harga rekanan")).toBeTruthy();
    expect(screen.queryByText(/margin default/)).toBeNull();
    // Verifikator hanya membaca (AC4).
    expect(screen.queryByRole("form", { name: "Atur margin" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    cleanup();
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien()} />);
    expect(await screen.findByText(/memakai margin default 5% dari harga rekanan/)).toBeTruthy();
  });

  // trace: US-809 AC1 (validasi lokal tanpa memanggil server; kirim basis poin atau Rupiah)
  test("Keuangan menyimpan margin persen dan nominal; isian salah tidak dikirim; galat server tampil", async () => {
    const aturMargin = vi.fn(() => ok({}));
    const detailFn = vi.fn(() => ok(detail()));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ aturMargin, detail: detailFn })} />);
    const form = await screen.findByRole("form", { name: "Atur margin" });
    fireEvent.change(within(form).getByLabelText("Margin (%)"), { target: { value: "120" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan margin" }));
    expect(within(form).getByText(/Isi persen 0 sampai 100/)).toBeTruthy();
    expect(aturMargin).not.toHaveBeenCalled();
    fireEvent.change(within(form).getByLabelText("Margin (%)"), { target: { value: "12,5" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan margin" }));
    await waitFor(() => {
      expect(aturMargin).toHaveBeenCalledWith(REKANAN, "percent", 1250, null);
    });
    expect(await screen.findByText("Margin baru berlaku sekarang.")).toBeTruthy();
    fireEvent.change(within(form).getByLabelText("Jenis margin"), { target: { value: "fixed" } });
    fireEvent.change(within(form).getByLabelText("Margin (Rp)"), { target: { value: "25.000" } });
    fireEvent.change(within(form).getByLabelText("Berlaku mulai (opsional)"), { target: { value: "2090-01-01T08:00" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan margin" }));
    await waitFor(() => {
      expect(aturMargin).toHaveBeenLastCalledWith(REKANAN, "fixed", 25_000, "2090-01-01T08:00:00+07:00");
    });
    aturMargin.mockImplementationOnce(() =>
      gagal(409, RC.konflikStatus),
    );
    fireEvent.change(within(form).getByLabelText("Margin (Rp)"), { target: { value: "0" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan margin" }));
    expect(await within(form).findByText("Margin belum tersimpan")).toBeTruthy();
  });
});

describe("biaya rekanan klinik dan lab (US-810)", () => {
  // trace: US-810 AC1 (jenis tidak ada/langganan/per pendaftaran; hanya klinik dan lab)
  test("model: label per jenis dan hanya klinik/lab", () => {
    expect(labelBiayaRekanan({ fee_type: "monthly_subscription", amount_idr: 500_000 })).toBe("Rp500.000 per bulan");
    expect(labelBiayaRekanan({ fee_type: "per_registration", amount_idr: 0 })).toBe("Rp0 per pendaftaran");
    expect(labelBiayaRekanan({ fee_type: "none", amount_idr: null })).toBe("Tidak ada biaya rekanan");
    expect(labelBiayaRekanan({ fee_type: "per_registration", amount_idr: null })).toBe("Biaya rekanan tidak dikenal");
    expect(bolehBiayaRekanan("clinic")).toBe(true);
    expect(bolehBiayaRekanan("lab")).toBe(true);
    for (const t of ["pharmacy", "beauty_store", "medical_device_store"]) expect(bolehBiayaRekanan(t)).toBe(false);
  });

  // trace: US-810 AC1 (riwayat; Verifikator hanya membaca; bagian tidak tampil untuk rekanan selain klinik/lab)
  test("riwayat tampil; belum diatur diberi tahu; outlet tidak punya bagian biaya rekanan", async () => {
    const d = detail({
      partner_type: "lab",
      partner_fee_rules: [
        { partner_fee_rule_id: "f3", fee_type: "none", amount_idr: null, effective_from: "2090-01-01T00:00:00Z", state: "scheduled" },
        { partner_fee_rule_id: "f2", fee_type: "per_registration", amount_idr: 25_000, effective_from: LAMPAU, state: "in_effect" },
        { partner_fee_rule_id: "f1", fee_type: "monthly_subscription", amount_idr: 500_000, effective_from: "2026-11-01T03:00:00Z", state: "superseded" },
      ],
    });
    const { container } = render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Verifikator"]} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByRole("heading", { name: "Biaya rekanan" })).toBeTruthy();
    expect(screen.getByText("Rp25.000 per pendaftaran")).toBeTruthy();
    expect(screen.getByText("Rp500.000 per bulan")).toBeTruthy();
    expect(screen.getByText("Tidak ada biaya rekanan")).toBeTruthy();
    expect(screen.queryByText("Belum ada biaya rekanan yang berlaku")).toBeNull();
    expect(screen.queryByRole("form", { name: "Atur biaya rekanan" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    cleanup();
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien()} />);
    expect(await screen.findByText("Belum ada biaya rekanan yang berlaku")).toBeTruthy();
    expect(screen.getByRole("form", { name: "Atur biaya rekanan" })).toBeTruthy();
    cleanup();
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(detail({ partner_type: "pharmacy" })) })} />);
    expect(await screen.findByRole("heading", { name: "Margin" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Biaya rekanan" })).toBeNull();
    expect(screen.queryByRole("form", { name: "Atur biaya rekanan" })).toBeNull();
  });

  // trace: US-810 AC1 (validasi lokal tanpa memanggil server; tanpa biaya tidak mengirim nominal; galat server tampil)
  test("Keuangan menyimpan langganan, per pendaftaran mendatang, dan tanpa biaya; isian salah tidak dikirim", async () => {
    const aturBiayaRekanan = vi.fn(() => ok({}));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ aturBiayaRekanan })} />);
    const form = await screen.findByRole("form", { name: "Atur biaya rekanan" });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    expect(within(form).getByText(/Isi nominal Rupiah tanpa desimal/)).toBeTruthy();
    fireEvent.change(within(form).getByLabelText("Nominal per bulan (Rp)"), { target: { value: "-5" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    expect(aturBiayaRekanan).not.toHaveBeenCalled();
    fireEvent.change(within(form).getByLabelText("Nominal per bulan (Rp)"), { target: { value: "500.000" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    await waitFor(() => {
      expect(aturBiayaRekanan).toHaveBeenCalledWith(REKANAN, "monthly_subscription", 500_000, null);
    });
    expect(await screen.findByText("Biaya rekanan baru berlaku sekarang.")).toBeTruthy();
    fireEvent.change(within(form).getByLabelText("Jenis biaya rekanan"), { target: { value: "per_registration" } });
    fireEvent.change(within(form).getByLabelText("Nominal per pendaftaran (Rp)"), { target: { value: "25000" } });
    fireEvent.change(within(form).getByLabelText("Berlaku mulai (opsional)"), { target: { value: "2090-01-01T08:00" } });
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    await waitFor(() => {
      expect(aturBiayaRekanan).toHaveBeenLastCalledWith(REKANAN, "per_registration", 25_000, "2090-01-01T08:00:00+07:00");
    });
    fireEvent.change(within(form).getByLabelText("Jenis biaya rekanan"), { target: { value: "none" } });
    expect(within(form).queryByLabelText(/Nominal/)).toBeNull();
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    await waitFor(() => {
      expect(aturBiayaRekanan).toHaveBeenLastCalledWith(REKANAN, "none", null, null);
    });
    aturBiayaRekanan.mockImplementationOnce(() =>
      gagal(422, RC.dataTidakValid, [{ field: "partner_id", message: "Biaya rekanan hanya untuk klinik dan lab" }]),
    );
    fireEvent.click(within(form).getByRole("button", { name: "Simpan biaya rekanan" }));
    expect(await within(form).findByText("Biaya rekanan belum tersimpan")).toBeTruthy();
  });
});

describe("PengaturanPajak", () => {
  test("pengaturan kosong memperingatkan pesanan ditolak; perlakuan biaya disimpan", async () => {
    const data: DataPajak = { platform_tax_profiles: [], fee_treatments: [], tax_rate: null };
    const perlakuan = vi.fn(() => ok({}));
    const { container } = render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(data), perlakuanBiaya: perlakuan })} />);
    expect(await screen.findByText("Pengaturan pajak belum lengkap")).toBeTruthy();
    expect(screen.getByText("Tarif PPN belum diatur.")).toBeTruthy();
    expect(screen.getAllByText("Belum diisi")).toHaveLength(2);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(screen.getByLabelText("Perlakuan PPN"), { target: { value: "exempt" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perlakuan PPN" }));
    await waitFor(() => {
      expect(perlakuan).toHaveBeenCalledWith("platform_fee", "exempt", null);
    });
  });

  test("pengaturan lengkap tanpa peringatan; NPWP hanya 4 digit", async () => {
    const data: DataPajak = {
      platform_tax_profiles: [{ tax_profile_id: REK, is_pkp: true, npwp_last4: "2345", effective_from: LAMPAU }],
      fee_treatments: [{ fee_treatment_id: REKANAN, fee_kind: "platform_fee", tax_treatment: "taxable", effective_from: LAMPAU }],
      tax_rate: { rate_bp: 1_100, effective_from: LAMPAU },
    };
    render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(data) })} />);
    expect(await screen.findByText("PKP · NPWP •••• 2345")).toBeTruthy();
    expect(screen.queryByText("Pengaturan pajak belum lengkap")).toBeNull();
    expect(screen.getByText("11%")).toBeTruthy();
  });
});

describe("BiayaPembayaran (CR-057 Paket 1C, US-1927)", () => {
  const MENDATANG = "2099-01-01T00:00:00Z";
  const tarif = (o: Partial<TarifPembayaran> = {}): TarifPembayaran => ({
    payment_method_fee_id: REK,
    method_code: "VIRTUAL_ACCOUNT_BCA",
    display_name: "Virtual account BCA",
    fee_type: "fixed",
    fixed_idr: 4_000,
    percent_bp: null,
    charged_to: "payer",
    effective_from: LAMPAU,
    ...o,
  });
  const pajakLengkap: DataPajak = {
    platform_tax_profiles: [],
    fee_treatments: [{ fee_treatment_id: REKANAN, fee_kind: "payment_fee", tax_treatment: "taxable", effective_from: LAMPAU }],
    tax_rate: null,
  };

  test("model: kode metode, persen ke basis poin, ringkasan, dan contoh biaya sama dengan rumus server", () => {
    expect(kodeMetode("va", " bank mandiri ")).toBe("VIRTUAL_ACCOUNT_BANK_MANDIRI");
    expect(kodeMetode("qris", "x")).toBe("QRIS");
    expect(kodeMetode("kartu", "")).toBe("CREDIT_CARD");
    expect(kodeBankSah("BCA")).toBe(true);
    expect(kodeBankSah("")).toBe(false);
    expect(kodeBankSah("BCA!")).toBe(false);
    expect(persenKeBp("0,7")).toBe(70);
    expect(persenKeBp("2.25")).toBe(225);
    expect(persenKeBp("100")).toBe(10_000);
    expect(persenKeBp("100,01")).toBeUndefined();
    expect(persenKeBp("0,725")).toBeUndefined();
    expect(persenKeBp("-1")).toBeUndefined();
    expect(bpKePersen(70)).toBe("0,7%");
    expect(bpKePersen(225)).toBe("2,25%");
    expect(bpKePersen(1_000)).toBe("10%");
    expect(ringkasTarif({ fee_type: "fixed_plus_percent", fixed_idr: 1_000, percent_bp: 25 })).toBe("Rp1.000 + 0,25%");
    expect(ringkasTarif({ fee_type: "none", fixed_idr: null, percent_bp: null })).toBe("Tanpa biaya");
    // Setengah ke atas: 100 × 0,5% = 0,5 -> 1; 0,49% -> 0.
    expect(contohBiaya({ fee_type: "percent", fixed_idr: null, percent_bp: 50 }, 100)).toBe(1);
    expect(contohBiaya({ fee_type: "percent", fixed_idr: null, percent_bp: 49 }, 100)).toBe(0);
    expect(contohBiaya({ fee_type: "fixed_plus_percent", fixed_idr: 2_000, percent_bp: 290 }, 1_000_000)).toBe(31_000);
  });

  test("tanpa tarif: peringatan metode tidak ditawarkan dan PPN biaya belum diisi; tanpa pelanggaran a11y", async () => {
    const { container } = render(
      <BiayaPembayaran
        csrfToken="c"
        klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok({ platform_tax_profiles: [], fee_treatments: [], tax_rate: null }) })}
      />,
    );
    expect(await screen.findByText("Belum ada tarif berlaku")).toBeTruthy();
    expect(screen.getByText("Perlakuan PPN biaya layanan pembayaran belum diisi")).toBeTruthy();
    expect(screen.getByText("Belum ada tarif yang diisi.")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("tabel memisahkan tarif berlaku dan mendatang serta siapa yang menanggung", async () => {
    const data = [
      tarif({ payment_method_fee_id: "a", effective_from: MENDATANG, fee_type: "fixed_plus_percent", fixed_idr: 1_000, percent_bp: 25 }),
      tarif({ payment_method_fee_id: "b" }),
      tarif({ payment_method_fee_id: "c", method_code: "QRIS", display_name: "QRIS", fee_type: "percent", fixed_idr: null, percent_bp: 70, charged_to: "partner_share" }),
    ];
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaran: () => ok(data), pengaturanPajak: () => ok(pajakLengkap) })} />);
    const tabel = await screen.findByRole("table", { name: "Tarif biaya layanan pembayaran per metode" });
    const va = within(tabel).getByRole("row", { name: /Virtual account BCA/ });
    expect(within(va).getByText("Rp4.000")).toBeTruthy();
    expect(within(va).getByText("Rp1.000 + 0,25%")).toBeTruthy();
    expect(within(va).getByText("Ditambahkan ke tagihan HR")).toBeTruthy();
    const qris = within(tabel).getByRole("row", { name: /QRIS/ });
    expect(within(qris).getByText("0,7%")).toBeTruthy();
    expect(within(qris).getByText("Dipotong dari bagian klinik")).toBeTruthy();
    expect(screen.queryByText("Belum ada tarif berlaku")).toBeNull();
    expect(screen.queryByText("Perlakuan PPN biaya layanan pembayaran belum diisi")).toBeNull();
  });

  test("QRIS selalu dikirim sebagai potongan bagian klinik dengan persen dalam basis poin; pratinjau HR tanpa biaya", async () => {
    const simpan = vi.fn(() => ok({}));
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok(pajakLengkap), simpanTarifPembayaran: simpan })} />);
    fireEvent.click(await screen.findByRole("radio", { name: "QRIS" }));
    fireEvent.change(screen.getByLabelText("Jenis tarif"), { target: { value: "percent" } });
    fireEvent.change(screen.getByLabelText("Persentase (%)"), { target: { value: "0,7" } });
    expect(screen.getByText(/bagian klinik dikurangi/)).toBeTruthy();
    expect(screen.getByText("Rp70.000")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith({ method_code: "QRIS", display_name: "QRIS", fee_type: "percent", percent_bp: 70, charged_to: "partner_share" }, null);
    });
    expect(await screen.findByText("Tarif QRIS tersimpan.")).toBeTruthy();
  });

  test("virtual account: kode bank wajib; galat isian server tampil di isiannya", async () => {
    const simpan = vi.fn(() => gagal(422, RC.dataTidakValid, [{ field: "fixed_idr", message: "Biaya tetap harus 0 sampai 999.999.999.999 rupiah" }]));
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok(pajakLengkap), simpanTarifPembayaran: simpan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Simpan tarif" }));
    expect(await screen.findByText("Isi kode bank sesuai DOKU, misalnya BCA atau BANK_MANDIRI.")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Kode bank di DOKU"), { target: { value: "bca" } });
    expect(screen.getByLabelText<HTMLInputElement>("Nama metode untuk HR").value).toBe("Virtual account BCA");
    fireEvent.change(screen.getByLabelText("Biaya tetap (Rp)"), { target: { value: "4.000" } });
    expect(screen.getByText("Rp10.004.000")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith(
        { method_code: "VIRTUAL_ACCOUNT_BCA", display_name: "Virtual account BCA", fee_type: "fixed", fixed_idr: 4_000, charged_to: "payer" },
        null,
      );
    });
    expect(await screen.findByText("Biaya tetap harus 0 sampai 999.999.999.999 rupiah")).toBeTruthy();
    expect(screen.getByText("Tarif belum tersimpan")).toBeTruthy();
  });
});
