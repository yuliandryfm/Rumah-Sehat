import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienKeuanganRekanan,
  galatKeuangan,
  type BarisBiayaRekanan,
  type BarisMargin,
  type BarisTarifPpn,
  type Gagal,
  type HalamanRiwayat,
  type Hasil,
  type KeuanganRekanan,
  type KlienKeuanganRekanan,
  type PengaturanPajak as DataPajak,
  type Rekening,
  type RingkasanRekanan,
  type TarifPembayaran,
  type TarifPembayaranPasien,
} from "../../lib/keuangan-rekanan/klien.ts";
import {
  berlakuMulaiKeIso,
  bpKePersen,
  contohBiaya,
  idSettlementSah,
  kodeBankSah,
  kodeLainSah,
  kodeMetode,
  labelJenisTarif,
  labelPembebanan,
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
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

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
  current_margin_rule: null,
  default_margin_percent_bp: 500,
  current_partner_fee_rule: null,
  ...o,
});

const halaman = <T,>(items: readonly T[], nextCursor: string | null = null): Promise<Hasil<HalamanRiwayat<T>>> =>
  ok({ items, hasMore: nextCursor !== null, nextCursor });

const M3: BarisMargin = { margin_rule_id: "m3", margin_type: "percent", percent_bp: 0, fixed_idr: null, effective_from: "2090-01-01T00:00:00Z", state: "scheduled" };
const M2: BarisMargin = { margin_rule_id: "m2", margin_type: "fixed", percent_bp: null, fixed_idr: 25_000, effective_from: LAMPAU, state: "in_effect" };
const M1: BarisMargin = { margin_rule_id: "m1", margin_type: "percent", percent_bp: 1500, fixed_idr: null, effective_from: "2026-11-01T03:00:00Z", state: "superseded" };
const F3: BarisBiayaRekanan = { partner_fee_rule_id: "f3", fee_type: "none", amount_idr: null, effective_from: "2090-01-01T00:00:00Z", state: "scheduled" };
const F2: BarisBiayaRekanan = { partner_fee_rule_id: "f2", fee_type: "per_registration", amount_idr: 25_000, effective_from: LAMPAU, state: "in_effect" };
const F1: BarisBiayaRekanan = {
  partner_fee_rule_id: "f1",
  fee_type: "monthly_subscription",
  amount_idr: 500_000,
  effective_from: "2026-11-01T03:00:00Z",
  state: "superseded",
};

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
    riwayatMargin: () => halaman<BarisMargin>([]),
    riwayatBiayaRekanan: () => halaman<BarisBiayaRekanan>([]),
    batalkanMargin: tolak,
    batalkanBiayaRekanan: tolak,
    aturTarifPpn: tolak,
    riwayatTarifPpn: () => halaman<BarisTarifPpn>([]),
    batalkanTarifPpn: tolak,
    profilPajakKlinik: tolak,
    pengaturanPajak: tolak,
    profilPajakRuangSehat: tolak,
    perlakuanBiaya: tolak,
    tarifPembayaran: tolak,
    simpanTarifPembayaran: tolak,
    tarifPembayaranPasien: tolak,
    simpanTarifPembayaranPasien: tolak,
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

  // trace: TD-655 (riwayat berpaginasi cursor), TD-674 (pembatalan dengan alasan)
  test("klien riwayat mengirim cursor dan membaca halaman; pembatalan mengirim alasan", async () => {
    const panggilan: [string, string, unknown][] = [];
    const f = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      const u = new URL(r.url);
      panggilan.push([r.method, `${u.pathname}${u.search}`, r.method === "POST" ? await r.json() : null]);
      if (r.method === "GET") return Response.json(amplop({ items: [M3], next_cursor: "c2", has_more: true }), { status: 200 });
      return Response.json(amplop({ cancelled: true }), { status: 200 });
    });
    const k = buatKlienKeuanganRekanan("t", { basis: "http://bff.test/bff", fetch: f });
    expect(await k.riwayatMargin(REKANAN, null)).toEqual({ ok: true, data: { items: [M3], hasMore: true, nextCursor: "c2" } });
    await k.riwayatBiayaRekanan(REKANAN, "c2");
    expect((await k.batalkanMargin(REKANAN, "m3", "salah tanggal")).ok).toBe(true);
    await k.batalkanBiayaRekanan(REKANAN, "f3", "belum disepakati");
    expect(panggilan).toEqual([
      ["GET", `/bff/backoffice/v1/partners/${REKANAN}/margin-rules`, null],
      ["GET", `/bff/backoffice/v1/partners/${REKANAN}/partner-fee-rules?cursor=c2`, null],
      ["POST", `/bff/backoffice/v1/partners/${REKANAN}/margin-rules/m3/cancel`, { reason: "salah tanggal" }],
      ["POST", `/bff/backoffice/v1/partners/${REKANAN}/partner-fee-rules/f3/cancel`, { reason: "belum disepakati" }],
    ]);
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
    // Pajak dan rekening tampil dua kali di DOM: kolomnya (desktop) dan ringkasan berlabel (ponsel, TD-1501).
    expect(within(tabel).getAllByText("Profil pajak belum diisi")).toHaveLength(2);
    expect(within(tabel).getAllByText("Belum ada rekening Aktif")).toHaveLength(2);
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

  // trace: TD-630 (formulir profil pajak terisi dari profil yang berlaku)
  test("profil pajak klinik: formulir terisi dari profil yang berlaku sekarang, bukan dari profil mendatang", async () => {
    const simpan = vi.fn(() => ok({}));
    const profil = [
      { tax_profile_id: "p3", is_pkp: false, npwp_last4: null, effective_from: "2090-01-01T00:00:00Z" },
      { tax_profile_id: "p2", is_pkp: true, npwp_last4: "2345", effective_from: LAMPAU },
      { tax_profile_id: "p1", is_pkp: false, npwp_last4: null, effective_from: "2026-11-01T03:00:00Z" },
    ];
    const { container } = render(
      <DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(detail({ tax_profiles: profil })), profilPajakKlinik: simpan })} />,
    );
    const pkp = await screen.findByRole<HTMLInputElement>("checkbox", { name: "Pengusaha Kena Pajak (PKP)" });
    expect(pkp.checked).toBe(true);
    expect(screen.getByText("Terisi dari profil yang berlaku sekarang: PKP · NPWP •••• 2345.")).toBeTruthy();
    // NPWP lengkap tidak pernah ada di browser: isian kosong dengan 4 digit acuan, wajib diketik ulang (negatif).
    const npwp = screen.getByLabelText<HTMLInputElement>("NPWP");
    expect(npwp.value).toBe("");
    expect(screen.getByText("Ketik ulang 16 angka NPWP. NPWP berlaku berakhiran 2345; nomor lengkap tidak pernah ditampilkan.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan profil pajak" }));
    expect(screen.getByText("NPWP wajib 16 angka untuk Pengusaha Kena Pajak.")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
    expect(await pelanggaranA11y(container)).toEqual([]);
    // Mengubah ke Bukan PKP dari isian terisi: dikirim tanpa NPWP.
    fireEvent.click(pkp);
    fireEvent.click(screen.getByRole("button", { name: "Simpan profil pajak" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith(REKANAN, false, null, null);
    });
  });

  test("negatif: tanpa profil berlaku formulir mulai dari Bukan PKP; profil baru yang berlaku segera memperbarui isian", async () => {
    let profil: KeuanganRekanan["tax_profiles"] = [];
    const simpan = vi.fn(() => {
      profil = [{ tax_profile_id: "p9", is_pkp: true, npwp_last4: "9012", effective_from: LAMPAU }];
      return ok({});
    });
    render(
      <DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(detail({ tax_profiles: profil })), profilPajakKlinik: simpan })} />,
    );
    const pkp = await screen.findByRole<HTMLInputElement>("checkbox", { name: "Pengusaha Kena Pajak (PKP)" });
    expect(pkp.checked).toBe(false);
    expect(screen.getByText("Belum ada profil pajak yang berlaku. Isi status PKP lalu simpan.")).toBeTruthy();
    fireEvent.click(pkp);
    fireEvent.change(screen.getByLabelText("NPWP"), { target: { value: "0000000000009012" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan profil pajak" }));
    expect(await screen.findByText("Terisi dari profil yang berlaku sekarang: PKP · NPWP •••• 9012.")).toBeTruthy();
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "Pengusaha Kena Pajak (PKP)" }).checked).toBe(true);
    expect(screen.getByLabelText<HTMLInputElement>("NPWP").value).toBe("");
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
    const d = detail({ current_margin_rule: M2 });
    const { container } = render(
      <DetailKeuanganRekanan
        csrfToken="c"
        partnerId={REKANAN}
        subPeran={["Verifikator"]}
        klien={klien({ detail: () => ok(d), riwayatMargin: () => halaman([M3, M2, M1]) })}
      />,
    );
    expect(await screen.findByText("Rp25.000 per peserta")).toBeTruthy();
    expect(screen.getByText("0% dari harga rekanan")).toBeTruthy();
    expect(screen.getByText("15% dari harga rekanan")).toBeTruthy();
    expect(screen.getByText("Mendatang")).toBeTruthy();
    expect(screen.getByText("Berlaku sekarang")).toBeTruthy();
    expect(screen.queryByText(/margin default/)).toBeNull();
    // Verifikator hanya membaca (AC4): tanpa formulir dan tanpa tombol batal jadwal.
    expect(screen.queryByRole("form", { name: "Atur margin" })).toBeNull();
    expect(screen.queryByRole("button", { name: /Batalkan jadwal/ })).toBeNull();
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
    const d = detail({ partner_type: "lab", current_partner_fee_rule: F2 });
    const { container } = render(
      <DetailKeuanganRekanan
        csrfToken="c"
        partnerId={REKANAN}
        subPeran={["Verifikator"]}
        klien={klien({ detail: () => ok(d), riwayatBiayaRekanan: () => halaman([F3, F2, F1]) })}
      />,
    );
    expect(await screen.findByRole("heading", { name: "Biaya rekanan" })).toBeTruthy();
    expect(await screen.findByText("Rp25.000 per pendaftaran")).toBeTruthy();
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

describe("riwayat berpaginasi dan pembatalan jadwal (TD-655, TD-674)", () => {
  // trace: TD-655 (terbaru dulu, halaman berikutnya lewat cursor; tombol hilang di halaman terakhir)
  test("riwayat margin dimuat per halaman dengan cursor", async () => {
    const riwayatMargin = vi.fn((_: string, cursor: string | null) => (cursor === null ? halaman([M3, M2], "c1") : halaman([M1])));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Verifikator"]} klien={klien({ detail: () => ok(detail({ current_margin_rule: M2 })), riwayatMargin })} />);
    expect(await screen.findByText("Rp25.000 per peserta")).toBeTruthy();
    expect(screen.queryByText("15% dari harga rekanan")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan riwayat lebih lama" }));
    expect(await screen.findByText("15% dari harga rekanan")).toBeTruthy();
    expect(riwayatMargin).toHaveBeenLastCalledWith(REKANAN, "c1");
    expect(screen.queryByRole("button", { name: "Tampilkan riwayat lebih lama" })).toBeNull();
    // Urutan tetap terbaru dulu setelah halaman digabung.
    const bagian = screen.getByRole("group", { name: "Riwayat margin" });
    expect(within(bagian).getAllByRole("listitem").map((li) => li.querySelector("strong")?.textContent)).toEqual([
      "0% dari harga rekanan",
      "Rp25.000 per peserta",
      "15% dari harga rekanan",
    ]);
  });

  // trace: TD-655 negatif: galat memuat riwayat tampil dengan coba lagi
  test("negatif: riwayat gagal dimuat menampilkan galat dan dapat dicoba lagi", async () => {
    const riwayatMargin = vi.fn(() => gagal(503, null) as Promise<Hasil<HalamanRiwayat<BarisMargin>>>);
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ riwayatMargin })} />);
    expect(await screen.findByText("Riwayat gagal dimuat")).toBeTruthy();
    riwayatMargin.mockImplementationOnce(() => halaman([M3]));
    fireEvent.click(screen.getByRole("button", { name: "Coba lagi" }));
    expect(await screen.findByText("0% dari harga rekanan")).toBeTruthy();
  });

  // trace: TD-674 (hanya baris terjadwal, konfirmasi dengan alasan wajib, riwayat dimuat ulang), DD §0.8 butir 2
  test("Keuangan membatalkan margin terjadwal lewat dialog dengan alasan wajib", async () => {
    const batalkanMargin = vi.fn(() => ok({}));
    const detailFn = vi.fn(() => ok(detail({ current_margin_rule: M2 })));
    const riwayatMargin = vi.fn(() => halaman([M3, M2, M1]));
    const { container } = render(
      <DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: detailFn, riwayatMargin, batalkanMargin })} />,
    );
    expect(await screen.findByText("0% dari harga rekanan")).toBeTruthy();
    // Hanya baris terjadwal yang punya tombol batal.
    const tombol = screen.getAllByRole("button", { name: /^Batalkan jadwal margin/ });
    expect(tombol).toHaveLength(1);
    expect(tombol[0]?.getAttribute("aria-label")).toMatch(/0% dari harga rekanan mulai/);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: /^Batalkan jadwal margin/ }));
    const dialog = await screen.findByRole("alertdialog", { name: "Batalkan jadwal margin?" });
    expect(within(dialog).getByText(/tidak akan berlaku/)).toBeTruthy();
    expect(await pelanggaranA11y(dialog)).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(within(dialog).getByText(/Tulis alasan pembatalan/)).toBeTruthy();
    expect(batalkanMargin).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "  salah tanggal  " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    await waitFor(() => {
      expect(batalkanMargin).toHaveBeenCalledWith(REKANAN, "m3", "salah tanggal");
    });
    expect(await screen.findByText(/Jadwal margin 0% dari harga rekanan mulai .* dibatalkan\./)).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    // Detail dan riwayat dimuat ulang.
    await waitFor(() => {
      expect(detailFn).toHaveBeenCalledTimes(2);
      expect(riwayatMargin).toHaveBeenCalledTimes(2);
    });
  });

  // trace: TD-674 negatif: kembali tanpa mengirim; 409 3005 (keburu berlaku/dibatalkan) diberi tahu dan riwayat dimuat ulang
  test("negatif: batal dialog tidak mengirim; 3005 diberi tahu dan riwayat dimuat ulang", async () => {
    const batalkanMargin = vi.fn(() => gagal(409, RC.konflikStatus));
    const riwayatMargin = vi.fn(() => halaman([M3, M2]));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ riwayatMargin, batalkanMargin })} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Batalkan jadwal margin/ }));
    let dialog = await screen.findByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Kembali" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(batalkanMargin).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /^Batalkan jadwal margin/ }));
    dialog = await screen.findByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "salah" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await screen.findByText(/sudah mulai berlaku atau sudah dibatalkan/)).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => {
      expect(riwayatMargin).toHaveBeenCalledTimes(2);
    });
  });

  // trace: TD-674 (biaya rekanan terjadwal dibatalkan; galat isian alasan dari server tetap di dialog)
  test("Keuangan membatalkan biaya rekanan terjadwal; galat alasan dari server tampil di dialog", async () => {
    const batalkanBiayaRekanan = vi.fn(() => gagal(422, RC.dataTidakValid, [{ field: "reason", message: "Isi alasan 1 sampai 500 karakter" }]));
    render(
      <DetailKeuanganRekanan
        csrfToken="c"
        partnerId={REKANAN}
        subPeran={["Keuangan"]}
        klien={klien({ detail: () => ok(detail({ partner_type: "lab", current_partner_fee_rule: F2 })), riwayatBiayaRekanan: () => halaman([F3, F2]), batalkanBiayaRekanan })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: /^Batalkan jadwal biaya rekanan Tidak ada biaya rekanan/ }));
    const dialog = await screen.findByRole("alertdialog", { name: "Batalkan jadwal biaya rekanan?" });
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await within(dialog).findByText("Isi alasan 1 sampai 500 karakter")).toBeTruthy();
    batalkanBiayaRekanan.mockImplementationOnce(() => ok({}) as unknown as Promise<Gagal>);
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await screen.findByText(/Jadwal biaya rekanan Tidak ada biaya rekanan mulai .* dibatalkan\./)).toBeTruthy();
    expect(batalkanBiayaRekanan).toHaveBeenLastCalledWith(REKANAN, "f3", "x");
  });
});

describe("PengaturanPajak", () => {
  test("pengaturan kosong memperingatkan pesanan ditolak; perlakuan biaya disimpan", async () => {
    const data: DataPajak = { platform_tax_profiles: [], fee_treatments: [], tax_rate: null };
    const perlakuan = vi.fn(() => ok({}));
    const { container } = render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(data), perlakuanBiaya: perlakuan })} />);
    expect(await screen.findByText("Pengaturan pajak belum lengkap")).toBeTruthy();
    expect(screen.getByText("Belum diatur")).toBeTruthy();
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
    // TD-630: formulir profil Ruang Sehat terisi dari profil yang berlaku.
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "Pengusaha Kena Pajak (PKP)" }).checked).toBe(true);
    expect(screen.getByText("Terisi dari profil yang berlaku sekarang: PKP · NPWP •••• 2345.")).toBeTruthy();
  });
});

describe("tarif PPN PB-21 (US-812 AC4)", () => {
  const kosong: DataPajak = { platform_tax_profiles: [], fee_treatments: [], tax_rate: null };
  const T2: BarisTarifPpn = { tax_rate_id: "t2", rate_bp: 1_200, effective_from: "2090-01-01T00:00:00Z", state: "scheduled" };
  const T1: BarisTarifPpn = { tax_rate_id: "t1", rate_bp: 1_100, effective_from: LAMPAU, state: "in_effect" };

  test("tarif berlaku segera disimpan setelah dialog konfirmasi menyebut tarifnya", async () => {
    const atur = vi.fn(() => ok({}));
    const { container } = render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(kosong), aturTarifPpn: atur })} />);
    expect(await screen.findByText("Pesanan ditolak sampai tarif PPN berlaku diatur.")).toBeTruthy();
    expect(await screen.findByText("Belum ada tarif PPN yang pernah diatur.")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(screen.getByLabelText("Tarif PPN (%)"), { target: { value: "11" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Simpan tarif PPN 11%?" });
    expect(within(dialog).getByText(/langsung berlaku untuk semua pesanan baru/)).toBeTruthy();
    expect(atur).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tarif" }));
    expect(await screen.findByText("Tarif PPN 11% berlaku sekarang untuk pesanan baru.")).toBeTruthy();
    expect(atur).toHaveBeenCalledWith(1_100, false, null);
  });

  test("tarif mendatang dikirim dengan zona WIB; isian tidak sah tidak dikirim", async () => {
    const atur = vi.fn(() => ok({}));
    render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(kosong), aturTarifPpn: atur })} />);
    const tarif = await screen.findByLabelText("Tarif PPN (%)");
    fireEvent.change(tarif, { target: { value: "101" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    expect(await screen.findByText("Isi tarif 0 sampai 100, paling banyak dua angka di belakang koma.")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.change(tarif, { target: { value: "12,5" } });
    fireEvent.change(within(screen.getByRole("form", { name: "Atur tarif PPN" })).getByLabelText("Berlaku mulai (opsional)"), { target: { value: "2090-01-02T08:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Simpan tarif PPN 12,5%?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(atur).toHaveBeenCalledWith(1_250, false, "2090-01-02T08:00:00+07:00");
    });
  });

  test("tarif 0% wajib dicentang konfirmasinya", async () => {
    const atur = vi.fn(() => ok({}));
    render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(kosong), aturTarifPpn: atur })} />);
    fireEvent.change(await screen.findByLabelText("Tarif PPN (%)"), { target: { value: "0" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    expect(await screen.findByText("Centang konfirmasi bila tarif PPN memang 0%.")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.click(screen.getByLabelText("Saya memastikan tarif PPN memang 0% (berbeda dengan tarif belum diatur)."));
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Simpan tarif PPN 0%?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(atur).toHaveBeenCalledWith(0, true, null);
    });
  });

  test("riwayat menandai tarif berlaku dan jadwal; jadwal dapat dibatalkan dengan alasan; bentrok waktu ditampilkan", async () => {
    const batalkan = vi.fn(() => ok({}));
    const atur = vi.fn(() => gagal(409, RC.konflikStatus));
    const data: DataPajak = { ...kosong, tax_rate: { rate_bp: 1_100, effective_from: LAMPAU } };
    render(
      <PengaturanPajak
        csrfToken="c"
        klien={klien({ pengaturanPajak: () => ok(data), riwayatTarifPpn: () => halaman([T2, T1]), batalkanTarifPpn: batalkan, aturTarifPpn: atur })}
      />,
    );
    expect(await screen.findByText("12%")).toBeTruthy();
    expect(screen.getAllByText("11%")).toHaveLength(2);
    expect(within(screen.getByRole("group", { name: "Riwayat tarif PPN" })).getByText("Mendatang")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Batalkan jadwal tarif PPN 12%/ }));
    const dialog = await screen.findByRole("alertdialog", { name: "Batalkan jadwal tarif PPN?" });
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "salah tanggal" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await screen.findByText(/Jadwal tarif PPN 12% mulai .* dibatalkan\./)).toBeTruthy();
    expect(batalkan).toHaveBeenCalledWith("t2", "salah tanggal");

    fireEvent.change(screen.getByLabelText("Tarif PPN (%)"), { target: { value: "11" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif PPN" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Simpan tarif" }));
    expect(await screen.findByText("Tarif PPN belum tersimpan")).toBeTruthy();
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
    // Segmen pasien: kode metode lain berformat kode DOKU, bukan QRIS; label pembebanan mengikuti segmen (AB-12).
    expect(kodeMetode("lain", " emoney ovo ")).toBe("EMONEY_OVO");
    expect(kodeLainSah("emoney-ovo")).toBe(true);
    expect(kodeLainSah("QRIS")).toBe(false);
    expect(kodeLainSah("O")).toBe(false);
    expect(kodeLainSah("OVO!")).toBe(false);
    expect(kodeLainSah("1OVO")).toBe(false);
    expect(labelPembebanan("pasien", "patient").label).toBe("Ditambahkan ke total pasien");
    expect(labelPembebanan("pasien", "partner_share").label).toBe("Dipotong dari bagian rekanan");
    expect(labelPembebanan("korporat", "partner_share").label).toBe("Dipotong dari bagian klinik");
    expect(labelJenisTarif("percent", "pasien")).toBe("Persentase dari harga layanan");
    expect(labelJenisTarif("percent", "korporat")).toBe("Persentase dari total invoice");
  });

  test("tanpa tarif: peringatan metode tidak ditawarkan dan PPN biaya belum diisi; tanpa pelanggaran a11y", async () => {
    const { container } = render(
      <BiayaPembayaran
        csrfToken="c"
        segmenAwal="korporat"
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
    render(<BiayaPembayaran csrfToken="c" segmenAwal="korporat" klien={klien({ tarifPembayaran: () => ok(data), pengaturanPajak: () => ok(pajakLengkap) })} />);
    const tabel = await screen.findByRole("table", { name: "Tarif biaya layanan pembayaran korporat per metode" });
    const va = within(tabel).getByRole("row", { name: /Virtual account BCA/ });
    expect(within(va).getByText("Rp4.000")).toBeTruthy();
    expect(within(va).getAllByText("Rp1.000 + 0,25%")).toBeTruthy();
    expect(within(va).getAllByText("Ditambahkan ke tagihan HR")).toBeTruthy();
    const qris = within(tabel).getByRole("row", { name: /QRIS/ });
    expect(within(qris).getByText("0,7%")).toBeTruthy();
    expect(within(qris).getAllByText("Dipotong dari bagian klinik")).toBeTruthy();
    expect(screen.queryByText("Belum ada tarif berlaku")).toBeNull();
    expect(screen.queryByText("Perlakuan PPN biaya layanan pembayaran belum diisi")).toBeNull();
  });

  test("QRIS selalu dikirim sebagai potongan bagian klinik dengan persen dalam basis poin; pratinjau HR tanpa biaya", async () => {
    const simpan = vi.fn(() => ok({}));
    render(
      <BiayaPembayaran
        csrfToken="c"
        segmenAwal="korporat"
        klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok(pajakLengkap), simpanTarifPembayaran: simpan })}
      />,
    );
    fireEvent.click(await screen.findByRole("radio", { name: /^QRIS/ }));
    fireEvent.change(screen.getByLabelText("Jenis tarif"), { target: { value: "percent" } });
    fireEvent.change(screen.getByLabelText("Persentase (%)"), { target: { value: "0,7" } });
    expect(screen.getByText(/bagian klinik dikurangi/)).toBeTruthy();
    expect(screen.getByText("Rp70.000")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith({ method_code: "QRIS", display_name: "QRIS", fee_type: "percent", percent_bp: 70, charged_to: "partner_share" }, null);
    });
    expect(await screen.findByText("Tarif QRIS untuk korporat tersimpan.")).toBeTruthy();
  });

  test("virtual account: kode bank wajib; galat isian server tampil di isiannya", async () => {
    const simpan = vi.fn(() => gagal(422, RC.dataTidakValid, [{ field: "fixed_idr", message: "Biaya tetap harus 0 sampai 999.999.999.999 rupiah" }]));
    render(
      <BiayaPembayaran
        csrfToken="c"
        segmenAwal="korporat"
        klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok(pajakLengkap), simpanTarifPembayaran: simpan })}
      />,
    );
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

describe("BiayaPembayaran segmen pasien (TD-749(g), AB-12)", () => {
  const MENDATANG = "2099-01-01T00:00:00Z";
  const tarifPasien = (o: Partial<TarifPembayaranPasien> = {}): TarifPembayaranPasien => ({
    payment_method_fee_id: REK,
    method_code: "VIRTUAL_ACCOUNT_BCA",
    display_name: "Virtual account BCA",
    fee_type: "fixed",
    fixed_idr: 2_500,
    percent_bp: null,
    charged_to: "patient",
    effective_from: LAMPAU,
    ...o,
  });

  test("bawaan segmen pasien: tanpa tarif = pasien belum dapat membayar; tanpa peringatan PPN korporat; tanpa pelanggaran a11y", async () => {
    const korporat = vi.fn(() => ok<readonly TarifPembayaran[]>([]));
    const { container } = render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok([]), tarifPembayaran: korporat })} />);
    expect(await screen.findByText("Belum ada tarif berlaku")).toBeTruthy();
    expect(screen.getByText(/Pasien belum dapat membayar pesanan di aplikasi/)).toBeTruthy();
    expect(screen.queryByText("Perlakuan PPN biaya layanan pembayaran belum diisi")).toBeNull();
    expect(screen.getByRole("button", { name: "Pasien" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("radio", { name: /^Metode lain/ })).toBeTruthy();
    expect(korporat).not.toHaveBeenCalled();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("tabel pasien: biaya non-QRIS ditambahkan ke total pasien, QRIS dipotong dari bagian rekanan", async () => {
    const data = [
      tarifPasien({ payment_method_fee_id: "a", effective_from: MENDATANG, fee_type: "fixed_plus_percent", fixed_idr: 1_000, percent_bp: 50 }),
      tarifPasien({ payment_method_fee_id: "b" }),
      tarifPasien({ payment_method_fee_id: "c", method_code: "QRIS", display_name: "QRIS", fee_type: "percent", fixed_idr: null, percent_bp: 70, charged_to: "partner_share" }),
    ];
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok(data) })} />);
    const tabel = await screen.findByRole("table", { name: "Tarif biaya layanan pembayaran pasien per metode" });
    const va = within(tabel).getByRole("row", { name: /Virtual account BCA/ });
    expect(within(va).getByText("Rp2.500")).toBeTruthy();
    expect(within(va).getAllByText("Rp1.000 + 0,5%")).toBeTruthy();
    expect(within(va).getAllByText("Ditambahkan ke total pasien")).toBeTruthy();
    const qris = within(tabel).getByRole("row", { name: /QRIS/ });
    expect(within(qris).getAllByText("Dipotong dari bagian rekanan")).toBeTruthy();
    expect(screen.queryByText("Belum ada tarif berlaku")).toBeNull();
  });

  test("QRIS pasien dikirim sebagai potongan bagian rekanan; pratinjau pasien tanpa biaya", async () => {
    const simpan = vi.fn(() => ok({}));
    const korporat = vi.fn(() => ok({}));
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok([]), simpanTarifPembayaranPasien: simpan, simpanTarifPembayaran: korporat })} />);
    fireEvent.click(await screen.findByRole("radio", { name: /^QRIS/ }));
    fireEvent.change(screen.getByLabelText("Jenis tarif"), { target: { value: "percent" } });
    fireEvent.change(screen.getByLabelText("Persentase (%)"), { target: { value: "0,7" } });
    expect(screen.getByText(/: pasien membayar/)).toBeTruthy();
    expect(screen.getByText(/; bagian rekanan/, { selector: "p" })).toBeTruthy();
    expect(screen.getByText("Rp1.050")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith({ method_code: "QRIS", display_name: "QRIS", fee_type: "percent", percent_bp: 70, charged_to: "partner_share" }, null);
    });
    expect(korporat).not.toHaveBeenCalled();
    expect(await screen.findByText("Tarif QRIS untuk pasien tersimpan.")).toBeTruthy();
  });

  test("virtual account pasien: biaya ditambahkan ke total pasien; tanggal mulai dikirim sebagai WIB", async () => {
    const simpan = vi.fn(() => ok({}));
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok([]), simpanTarifPembayaranPasien: simpan })} />);
    fireEvent.change(await screen.findByLabelText("Kode bank di DOKU"), { target: { value: "bni" } });
    expect(screen.getByLabelText<HTMLInputElement>("Nama metode untuk pasien").value).toBe("Virtual account BNI");
    fireEvent.change(screen.getByLabelText("Biaya tetap (Rp)"), { target: { value: "2.500" } });
    expect(screen.getByText("Rp152.500")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Berlaku mulai (opsional)"), { target: { value: "2099-01-01T08:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith(
        { method_code: "VIRTUAL_ACCOUNT_BNI", display_name: "Virtual account BNI", fee_type: "fixed", fixed_idr: 2_500, charged_to: "patient" },
        "2099-01-01T08:00:00+07:00",
      );
    });
  });

  test("metode lain: kode wajib berformat DOKU; galat kode dari server tampil di isian kode", async () => {
    const simpan = vi.fn(() => gagal(422, RC.dataTidakValid, [{ field: "method_code", message: "Kode metode harus huruf besar" }]));
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok([]), simpanTarifPembayaranPasien: simpan })} />);
    fireEvent.click(await screen.findByRole("radio", { name: /^Metode lain/ }));
    fireEvent.change(screen.getByLabelText("Biaya tetap (Rp)"), { target: { value: "1.000" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    expect(await screen.findByText("Isi kode metode sesuai DOKU: huruf, angka, atau garis bawah, misalnya EMONEY_OVO.")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Kode metode di DOKU"), { target: { value: "emoney ovo" } });
    fireEvent.change(screen.getByLabelText("Nama metode untuk pasien"), { target: { value: "OVO" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledWith({ method_code: "EMONEY_OVO", display_name: "OVO", fee_type: "fixed", fixed_idr: 1_000, charged_to: "patient" }, null);
    });
    expect(await screen.findByText("Kode metode harus huruf besar")).toBeTruthy();
  });

  test("pindah segmen memuat tarif korporat dengan pembebanan korporat", async () => {
    const data: readonly TarifPembayaran[] = [
      {
        payment_method_fee_id: "k",
        method_code: "CREDIT_CARD",
        display_name: "Kartu kredit",
        fee_type: "percent",
        fixed_idr: null,
        percent_bp: 290,
        charged_to: "payer",
        effective_from: LAMPAU,
      },
    ];
    render(<BiayaPembayaran csrfToken="c" klien={klien({ tarifPembayaranPasien: () => ok([]), tarifPembayaran: () => ok(data), pengaturanPajak: () => ok({ platform_tax_profiles: [], fee_treatments: [], tax_rate: null }) })} />);
    await screen.findByText("Belum ada tarif berlaku");
    fireEvent.click(screen.getByRole("button", { name: "Korporat" }));
    const tabel = await screen.findByRole("table", { name: "Tarif biaya layanan pembayaran korporat per metode" });
    expect(within(tabel).getAllByText("Ditambahkan ke tagihan HR")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Korporat" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByRole("radio", { name: /^Metode lain/ })).toBeNull();
    expect(screen.getByText("Perlakuan PPN biaya layanan pembayaran belum diisi")).toBeTruthy();
  });
});

// trace: TD-1501 (tabel keuangan rekanan di ponsel 390 px, pola tabel ringkas KEPUTUSAN-2220)
describe("tabel keuangan rekanan di ponsel", () => {
  test("Rekanan, Perjanjian korporat, dan Aksi tetap; rekening dan pajak berlabel di bawah nama rekanan", async () => {
    const item: RingkasanRekanan[] = [
      {
        partner_id: REKANAN,
        display_name: "Klinik Sehat Sentosa",
        legal_name: "PT Klinik Sehat Sentosa",
        partner_type: "clinic",
        city_name: "Makassar",
        lifecycle_status: "active",
        active_bank_name: "Bank Contoh",
        active_account_last4: "4567",
        has_pending_account: true,
        agreement_in_effect: true,
        is_pkp: true,
      },
    ];
    render(<DaftarKeuanganRekanan csrfToken="c" klien={klien({ daftar: () => ok(item) })} />);
    const tabel = await screen.findByRole("table", { name: "Keuangan rekanan" });
    periksaTabelRingkas(tabel, {
      tetap: ["Rekanan", "Perjanjian korporat", "Aksi"],
      sembunyi: ["Rekening settlement", "Pajak"],
      label: ["Rekening", "Pajak"],
    });
    expect(tabel.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("Bank Contoh •••• 4567 (ada pengajuan menunggu persetujuan)");
  });
});

// trace: TD-1700 (tabel detail Back Office di ponsel 390 px)
describe("tabel detail keuangan rekanan, biaya pembayaran, dan pajak di ponsel", () => {
  test("rekening settlement: Rekening dan Status tetap; ID settlement, dimasukkan, dan keputusan berlabel", async () => {
    const d = detail({
      settlement_accounts: [
        rekening(),
        rekening({ settlement_account_id: REKANAN, status: "rejected", decided_at: LAMPAU, reason_code: "data_mismatch", holder_mismatch_reason: "Nama singkatan", entered_by_me: true }),
      ],
    });
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(d) })} />);
    const tabel = await screen.findByRole("table", { name: "Rekening settlement" });
    periksaTabelRingkas(tabel, { tetap: ["Rekening", "Status"], sembunyi: ["ID settlement", "Dimasukkan", "Keputusan"], label: ["ID settlement", "Dimasukkan", "Keputusan"] });
    const [menunggu, ditolak] = [...tabel.querySelectorAll("tbody tr")].map((b) => b.querySelector(".rs-ringkas-ponsel")?.textContent ?? "");
    expect(menunggu).toContain("ID settlementSETTLE-0001");
    expect(menunggu).toContain("KeputusanBelum diputuskan");
    expect(ditolak).toContain("oleh Anda");
    expect(ditolak).toMatch(/Keputusan.+ · Alasan: .+ · Nama berbeda: Nama singkatan$/);
  });

  test("biaya pembayaran: Metode dan Berlaku sekarang tetap; penanggung dan tarif mendatang berlabel", async () => {
    const t = (o: Partial<TarifPembayaran>): TarifPembayaran => ({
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
    const data = [t({}), t({ payment_method_fee_id: "a", effective_from: "2099-01-01T00:00:00Z", fixed_idr: 5_000 })];
    render(<BiayaPembayaran csrfToken="c" segmenAwal="korporat" klien={klien({ tarifPembayaran: () => ok(data), pengaturanPajak: () => ok({ platform_tax_profiles: [], fee_treatments: [], tax_rate: null }) })} />);
    const tabel = await screen.findByRole("table", { name: "Tarif biaya layanan pembayaran korporat per metode" });
    periksaTabelRingkas(tabel, { tetap: ["Metode", "Berlaku sekarang"], sembunyi: ["Ditanggung", "Mendatang"], label: ["Ditanggung", "Mendatang"] });
    const ringkas = tabel.querySelector(".rs-ringkas-ponsel")?.textContent ?? "";
    expect(ringkas).toMatch(/^Ditanggung.*Ditambahkan ke tagihan HR/);
    expect(ringkas).toContain("MendatangRp5.000 mulai");
  });

  test("perlakuan PPN: Jenis biaya dan Berlaku sekarang tetap; jadwal mendatang berlabel (tanpa jadwal = tanda strip)", async () => {
    const data: DataPajak = {
      platform_tax_profiles: [],
      fee_treatments: [{ fee_treatment_id: REKANAN, fee_kind: "platform_fee", tax_treatment: "taxable", effective_from: LAMPAU }],
      tax_rate: null,
    };
    render(<PengaturanPajak csrfToken="c" klien={klien({ pengaturanPajak: () => ok(data) })} />);
    const tabel = await screen.findByRole("table", { name: "Perlakuan PPN jenis biaya" });
    periksaTabelRingkas(tabel, { tetap: ["Jenis biaya", "Berlaku sekarang"], sembunyi: ["Mendatang"], label: ["Mendatang"] });
    expect(tabel.querySelector(".rs-ringkas-ponsel")?.textContent).toBe("Mendatang-");
  });
});

// trace: bo34 (galat server RiwayatJadwal dan BiayaPembayaran lewat PesanGalat; 401 = "Masuk lagi")
describe("galat server lewat PesanGalat (bo34)", () => {
  const pajakLengkap: DataPajak = {
    platform_tax_profiles: [],
    fee_treatments: [{ fee_treatment_id: REKANAN, fee_kind: "payment_fee", tax_treatment: "taxable", effective_from: LAMPAU }],
    tax_rate: null,
  };
  const KASUS = [
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
  ] as const;

  test.each(KASUS)("RiwayatJadwal: pembatalan gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const batalkanMargin = vi.fn(() => gagal(status, kode));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(detail({ current_margin_rule: M2 })), riwayatMargin: () => halaman([M3, M2, M1]), batalkanMargin })} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Batalkan jadwal margin/ }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "salah tanggal" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    await within(dialog).findByText("Jadwal belum dibatalkan");
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
  });

  test("RiwayatJadwal: 422 isian alasan tampil di isian; 422 tanpa isian = galat server utuh (objek), tanpa tautan", async () => {
    const batalkanMargin = vi
      .fn()
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid, [{ field: "reason", message: "Alasan paling banyak 500 karakter" }]))
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid));
    render(<DetailKeuanganRekanan csrfToken="c" partnerId={REKANAN} subPeran={["Keuangan"]} klien={klien({ detail: () => ok(detail({ current_margin_rule: M2 })), riwayatMargin: () => halaman([M3, M2]), batalkanMargin })} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Batalkan jadwal margin/ }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan pembatalan (wajib)"), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await within(dialog).findByText("Alasan paling banyak 500 karakter")).toBeTruthy();
    expect(within(dialog).queryByText("Jadwal belum dibatalkan")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batalkan jadwal" }));
    expect(await within(dialog).findByText("Jadwal belum dibatalkan")).toBeTruthy();
    expect(within(dialog).queryByText("Alasan paling banyak 500 karakter")).toBeNull();
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });

  test.each(KASUS)("BiayaPembayaran: simpan tarif gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    render(
      <BiayaPembayaran
        csrfToken="c"
        segmenAwal="korporat"
        klien={klien({ tarifPembayaran: () => ok([]), pengaturanPajak: () => ok(pajakLengkap), simpanTarifPembayaran: () => gagal(status, kode) })}
      />,
    );
    fireEvent.click(await screen.findByRole("radio", { name: /^QRIS/ }));
    fireEvent.change(screen.getByLabelText("Jenis tarif"), { target: { value: "percent" } });
    fireEvent.change(screen.getByLabelText("Persentase (%)"), { target: { value: "0,7" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    const alert = (await screen.findByText("Tarif belum tersimpan")).closest<HTMLElement>("[role='alert']") ?? document.body;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    if (ada) expect(alert.textContent).toContain("Sesi Anda berakhir");
  });

  test("BiayaPembayaran: pesan isian charged_to dari server tetap tampil tanpa tautan", async () => {
    render(
      <BiayaPembayaran
        csrfToken="c"
        segmenAwal="korporat"
        klien={klien({
          tarifPembayaran: () => ok([]),
          pengaturanPajak: () => ok(pajakLengkap),
          simpanTarifPembayaran: () => gagal(422, RC.dataTidakValid, [{ field: "charged_to", message: "QRIS selalu dipotong dari bagian klinik" }]),
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("radio", { name: /^QRIS/ }));
    fireEvent.change(screen.getByLabelText("Jenis tarif"), { target: { value: "percent" } });
    fireEvent.change(screen.getByLabelText("Persentase (%)"), { target: { value: "0,7" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan tarif" }));
    expect(await screen.findByText("QRIS selalu dipotong dari bagian klinik")).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });
});
