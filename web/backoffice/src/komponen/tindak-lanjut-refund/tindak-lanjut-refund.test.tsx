// TD-2060: layar Keuangan tindak lanjut refund (Gagal, Perlu dicek) dan kewajiban rekanan di atas endpoint TD-1942.
// Data sintetis. Aturan CSS tabel ringkas dibuktikan E2E (web/e2e/backoffice-tindak-lanjut-refund.spec.ts).
import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi, type Mock } from "vitest";
import { bolehKeuangan } from "../../lib/tindak-lanjut-refund/akses.ts";
import {
  buatKlienTindakLanjut,
  galatTindakLanjut,
  type Gagal,
  type KewajibanRekanan,
  type KlienTindakLanjut,
  type RefundTindakLanjut,
} from "../../lib/tindak-lanjut-refund/klien.ts";
import { PESAN_MIRIP_REKENING, labelAlasan, labelKasus, labelKelompok, periksaRujukan } from "../../lib/tindak-lanjut-refund/model.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { DaftarKewajibanRekanan } from "./DaftarKewajibanRekanan.tsx";
import { LayarBukanKeuangan } from "./LayarBukanKeuangan.tsx";
import { TindakLanjutRefund } from "./TindakLanjutRefund.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/refund-tindak-lanjut", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const ID_GAGAL = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01";
const ID_CEK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02";
const ID_TERKIRIM = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03";

const refund = (o: Partial<RefundTindakLanjut> = {}): RefundTindakLanjut => ({
  refund_id: ID_GAGAL,
  refund_case: "rf_05",
  status: "failed",
  amount_idr: 110000,
  created_at: "2027-03-01T03:00:00Z",
  status_changed_at: "2027-03-01T03:10:00Z",
  reason_code: "provider_rejected",
  sent_to_provider: true,
  requeue_allowed: true,
  manual_transfer_allowed: false,
  gateway_provider: "doku_simulation",
  gateway_order_ref: "PP-270301-4H8T2W",
  gateway_transaction_ref: "TRX-01",
  payment_method_code: "QRIS",
  order: {
    order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a30",
    order_number: "RS-270301-7K2M9Q",
    order_kind: "clinic_registration",
    status: "cancelled_by_partner",
    partner_name: "Klinik Sehat Sentosa",
  },
  partner_obligation: { partner_obligation_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", amount_idr: 100000, status: "open" },
  ...o,
});

const cek = refund({
  refund_id: ID_CEK,
  status: "needs_review",
  reason_code: "pb_19_elapsed",
  sent_to_provider: false,
  requeue_allowed: false,
  manual_transfer_allowed: true,
  gateway_provider: "doku",
  gateway_transaction_ref: null,
  partner_obligation: null,
  order: { ...refund().order, order_number: "RS-270302-8P3N4R" },
});

const terkirim = refund({
  refund_id: ID_TERKIRIM,
  status: "needs_review",
  reason_code: "pb_19_elapsed",
  sent_to_provider: true,
  requeue_allowed: false,
  manual_transfer_allowed: false,
  partner_obligation: null,
  order: { ...refund().order, order_number: "RS-270303-9Q4P5S" },
});

const kewajiban = (o: Partial<KewajibanRekanan> = {}): KewajibanRekanan => ({
  partner_obligation_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40",
  refund_id: ID_GAGAL,
  refund_status: "succeeded",
  partner_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a50",
  liability_group: "partner_cause",
  amount_idr: 100000,
  status: "open",
  created_at: "2027-03-01T03:00:00Z",
  status_changed_at: "2027-03-01T03:00:00Z",
  evidence_reference: null,
  reversed: false,
  reissues_partner_obligation_id: null,
  replacement_partner_obligation_id: null,
  order: refund().order,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, badan: unknown): Promise<Gagal> => Promise.resolve(galatTindakLanjut(status, badan));
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));
const hasilRefund = (status: string, replayed = false) => ({ refund_id: ID_CEK, status, status_changed_at: "2027-03-02T01:00:00Z", replayed });

/** Klien uji: setiap fungsi berupa properti `Mock` (bukan method) supaya dapat diperiksa tanpa melepas `this`. */
type KlienUji = { readonly [K in keyof KlienTindakLanjut]: Mock<KlienTindakLanjut[K]> };

function klienUji(o: Partial<KlienUji> = {}): KlienUji {
  return {
    daftarRefund: vi.fn<KlienTindakLanjut["daftarRefund"]>(() => ok({ item: [refund(), cek, terkirim], berikutnya: null })),
    kirimUlang: vi.fn<KlienTindakLanjut["kirimUlang"]>(() => ok(hasilRefund("processing"))),
    catatTransfer: vi.fn<KlienTindakLanjut["catatTransfer"]>(() => ok(hasilRefund("succeeded"))),
    daftarKewajiban: vi.fn<KlienTindakLanjut["daftarKewajiban"]>(() => ok({ item: [kewajiban()], berikutnya: null })),
    tandaiLunas: vi.fn<KlienTindakLanjut["tandaiLunas"]>(() =>
      ok({ partner_obligation_id: kewajiban().partner_obligation_id, status: "settled", status_changed_at: "2027-03-02T01:00:00Z", replayed: false }),
    ),
    ...o,
  };
}

describe("model, akses, dan klien tindak lanjut refund", () => {
  test("label kasus, kelompok, dan alasan dari kode; kode asing tidak ditebak", () => {
    expect(labelKasus("rf_05")).toBe("RF-05 · Dibatalkan rekanan");
    expect(labelKasus("rf_01")).toBe("RF-01 · Pembatalan pasien");
    expect(labelKasus("rf_99")).toBe("rf_99");
    expect(labelKelompok("platform_cause")).toBe("Penyebab platform");
    expect(labelKelompok("baru")).toBe("baru");
    expect(labelAlasan("pb_19_elapsed")).toMatch(/PB-19/);
    expect(labelAlasan("provider_rejected")).toBe("Kode alasan: provider_rejected");
    expect(labelAlasan(null)).toBeNull();
  });

  test("rujukan bukti: wajib, tanpa spasi, maks 128, dan 10 angka berturut-turut ditolak (ADR-005); 9 angka diterima", () => {
    expect(periksaRujukan("  ")).toMatch(/Isi nomor referensi/);
    expect(periksaRujukan("TRF 01")).toMatch(/tanpa spasi/);
    expect(periksaRujukan("A".repeat(129))).toMatch(/128/);
    expect(periksaRujukan("1234567890")).toBe(PESAN_MIRIP_REKENING);
    expect(periksaRujukan("TRF-0123456789")).toBe(PESAN_MIRIP_REKENING);
    expect(periksaRujukan("TRF-123456789")).toBeNull();
    expect(periksaRujukan(" TRF-270305-0042 ")).toBeNull();
  });

  test("hanya sub-peran Keuangan lolos penjaga halaman; profil tidak terbaca = tertutup", () => {
    expect(bolehKeuangan({ subPeran: ["Keuangan"] })).toBe(true);
    expect(bolehKeuangan({ subPeran: ["Verifikator", "Super Admin"] })).toBe(false);
    expect(bolehKeuangan(null)).toBe(false);
    render(<LayarBukanKeuangan judul="Tindak lanjut refund" />);
    expect(screen.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("klien memanggil endpoint lewat BFF dengan token CSRF, saringan, cursor, dan badan sesuai kontrak", async () => {
    const panggilan: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      const badan = r.method === "POST" ? await r.text() : "";
      panggilan.push(`${r.method} ${u.pathname}${u.search} ${r.headers.get("x-csrf-token") ?? ""} ${badan}`.trim());
      if (u.pathname.endsWith("/refunds") || u.pathname.endsWith("/partner-obligations"))
        return json(200, amplopDaftar([], { has_more: true, next_cursor: "c2" }));
      return json(200, { data: hasilRefund("succeeded"), metadata: { rc: RC.sukses } });
    });
    const k = buatKlienTindakLanjut("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const a = await k.daftarRefund(null, null);
    expect(a.ok && a.data.berikutnya).toBe("c2");
    await k.daftarRefund("needs_review", "c2");
    await k.kirimUlang(ID_GAGAL);
    await k.catatTransfer(ID_CEK, "TRF-270305-0042", 110000);
    await k.daftarKewajiban("settled", null);
    await k.tandaiLunas("0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", "PLN-270310-0007");
    expect(panggilan).toEqual([
      "GET /bff/backoffice/v1/refunds?limit=20 c",
      "GET /bff/backoffice/v1/refunds?limit=20&status=needs_review&cursor=c2 c",
      `POST /bff/backoffice/v1/refunds/${ID_GAGAL}/requeue c`,
      `POST /bff/backoffice/v1/refunds/${ID_CEK}/manual-transfer c {"evidence_reference":"TRF-270305-0042","transferred_amount_idr":110000}`,
      "GET /bff/backoffice/v1/partner-obligations?limit=20&status=settled c",
      'POST /bff/backoffice/v1/partner-obligations/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40/settlement c {"evidence_reference":"PLN-270310-0007"}',
    ]);
    const putus = buatKlienTindakLanjut("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const p = await putus.kirimUlang(ID_GAGAL);
    expect(!p.ok && p.status).toBe(503);
  });

  test("galat dipilih dari kode: 3232, 3005, 403, dan kode isian account_number_like/amount_mismatch", () => {
    expect(galatTindakLanjut(409, amplopGalat(RC.refundSudahDikirimPenyedia)).pesan).toMatch(/sudah pernah dikirim ke payment gateway/);
    expect(galatTindakLanjut(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/Status data ini sudah berubah/);
    expect(galatTindakLanjut(403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Menu ini hanya untuk sub-peran Keuangan.");
    const isian = galatTindakLanjut(
      422,
      amplopGalat(RC.dataTidakValid, [
        { field: "evidence_reference", code: "account_number_like", message: "x" },
        { field: "transferred_amount_idr", code: "amount_mismatch", message: "y" },
        { field: "lain", code: "required", message: "Pesan server" },
      ]),
    );
    expect(isian.isian.map((e) => e.message)).toEqual([PESAN_MIRIP_REKENING, expect.stringMatching(/harus sama dengan nominal refund/), "Pesan server"]);
  });
});

describe("layar tindak lanjut refund", () => {
  test("tabel: pesanan, kasus, referensi + SIMULASI, nominal, kewajiban rekanan, status + alasan; aksi sesuai yang sah", async () => {
    const klien = klienUji();
    const { container } = render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    const tabel = await screen.findByRole("table", { name: "Refund yang perlu ditindaklanjuti, paling lama di atas" });
    const [, satu, dua, tiga] = within(tabel).getAllByRole("row");
    if (satu === undefined || dua === undefined || tiga === undefined) throw new Error("baris kurang");
    expect(within(satu).getAllByText("RS-270301-7K2M9Q").length).toBeGreaterThan(0);
    expect(within(satu).getByText("RF-05 · Dibatalkan rekanan")).toBeTruthy();
    expect(within(satu).getAllByText("PP-270301-4H8T2W").length).toBeGreaterThan(0);
    expect(within(satu).getAllByText("SIMULASI").length).toBeGreaterThan(0);
    expect(within(satu).getByText("Gagal")).toBeTruthy();
    expect(within(satu).getByText("Kode alasan: provider_rejected")).toBeTruthy();
    expect(within(satu).getAllByText(/Kewajiban rekanan Rp100\.000 · Terbuka/).length).toBeGreaterThan(0);
    expect(within(satu).getByRole("button", { name: "Kirim ulang refund RS-270301-7K2M9Q" })).toBeTruthy();
    expect(within(satu).queryByRole("button", { name: /Catat transfer manual/ })).toBeNull();
    expect(within(dua).getByText("Perlu dicek")).toBeTruthy();
    expect(within(dua).getByRole("button", { name: "Catat transfer manual refund RS-270302-8P3N4R" })).toBeTruthy();
    expect(within(tiga).queryByRole("button")).toBeNull();
    expect(within(tiga).getByText("Sudah dikirim ke payment gateway")).toBeTruthy();
    expect(within(tiga).getByText("Tunggu status payment gateway")).toBeTruthy();
    expect(screen.getByText("Mode simulasi")).toBeTruthy();
    expect(klien.daftarRefund).toHaveBeenCalledWith(null, null);
    periksaTabelRingkas(tabel, {
      tetap: ["Pesanan", "Status", "Aksi"],
      sembunyi: ["Dibuat (WIB)", "Referensi pembayaran", "Nominal refund"],
      label: ["Nominal", "Dibuat", "Referensi", "Kewajiban rekanan"],
      aksiBawah: true,
    });
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("saringan status memuat ulang dari server; Muat lebih banyak menambah halaman berikutnya", async () => {
    const daftarRefund = vi.fn<KlienTindakLanjut["daftarRefund"]>((status, cursor) =>
      cursor === null ? ok({ item: [refund({ status: status ?? "failed" })], berikutnya: "c2" }) : ok({ item: [cek], berikutnya: null }),
    );
    render(<TindakLanjutRefund csrfToken="c" klien={klienUji({ daftarRefund })} />);
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Perlu dicek" }));
    await waitFor(() => {
      expect(daftarRefund).toHaveBeenLastCalledWith("needs_review", null);
    });
    expect(screen.getByRole("button", { name: "Perlu dicek" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByRole("button", { name: "Catat transfer manual refund RS-270302-8P3N4R" })).toBeTruthy();
    expect(daftarRefund).toHaveBeenLastCalledWith("needs_review", "c2");
  });

  test("Kirim ulang: konfirmasi lalu sukses, daftar dimuat ulang tanpa baris itu", async () => {
    const daftarRefund = vi
      .fn<KlienTindakLanjut["daftarRefund"]>()
      .mockReturnValueOnce(ok({ item: [refund()], berikutnya: null }))
      .mockReturnValue(ok({ item: [], berikutnya: null }));
    const klien = klienUji({ daftarRefund });
    render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: "Kirim ulang refund RS-270301-7K2M9Q" }));
    const dialog = screen.getByRole("alertdialog", { name: "Kirim ulang refund RS-270301-7K2M9Q?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Kirim ulang" }));
    expect(await screen.findByText("Refund RS-270301-7K2M9Q dikirim ulang ke payment gateway dan kembali Diproses.")).toBeTruthy();
    expect(klien.kirimUlang).toHaveBeenCalledWith(ID_GAGAL);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(await screen.findByText("Tidak ada refund yang perlu ditindaklanjuti")).toBeTruthy();
  });

  test("Kirim ulang ditolak 3005: pesan jelas di dialog dan daftar dimuat ulang", async () => {
    const klien = klienUji({ kirimUlang: vi.fn(() => gagal(409, amplopGalat(RC.konflikStatus))) });
    render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: "Kirim ulang refund RS-270301-7K2M9Q" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Kirim ulang" }));
    expect(await screen.findByText("Status sudah berubah")).toBeTruthy();
    expect(screen.getByText(/Status data ini sudah berubah/)).toBeTruthy();
    await waitFor(() => {
      expect(klien.daftarRefund).toHaveBeenCalledTimes(2);
    });
  });

  test("Catat transfer manual: nominal terisi dan terkunci, rujukan dikirim, sukses menampilkan Berhasil", async () => {
    const klien = klienUji({ daftarRefund: vi.fn(() => ok({ item: [cek], berikutnya: null })) });
    const { baseElement } = render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: "Catat transfer manual refund RS-270302-8P3N4R" }));
    const dialog = screen.getByRole("dialog", { name: "Catat transfer manual" });
    const nominal = within(dialog).getByLabelText<HTMLInputElement>("Nominal ditransfer");
    expect(nominal.value).toBe("Rp110.000");
    expect(nominal.readOnly).toBe(true);
    fireEvent.change(within(dialog).getByLabelText("Nomor referensi transfer"), { target: { value: " TRF-270305-0042 " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Catat transfer" }));
    expect(await screen.findByText("Transfer manual refund RS-270302-8P3N4R tercatat. Refund Berhasil dan pasien diberi tahu.")).toBeTruthy();
    expect(klien.catatTransfer).toHaveBeenCalledWith(ID_CEK, "TRF-270305-0042", 110000);
    expect(await pelanggaranA11y(baseElement)).toEqual([]);
  });

  test("rujukan mirip nomor rekening ditolak di browser tanpa memanggil API; galat server per isian tampil di isiannya", async () => {
    const catatTransfer = vi.fn<KlienTindakLanjut["catatTransfer"]>(() =>
      gagal(422, amplopGalat(RC.dataTidakValid, [{ field: "transferred_amount_idr", code: "amount_mismatch", message: "x" }])),
    );
    const klien = klienUji({ daftarRefund: vi.fn(() => ok({ item: [cek], berikutnya: null })), catatTransfer });
    render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: "Catat transfer manual refund RS-270302-8P3N4R" }));
    const dialog = screen.getByRole("dialog", { name: "Catat transfer manual" });
    const isian = within(dialog).getByLabelText("Nomor referensi transfer");
    fireEvent.change(isian, { target: { value: "0012345678901" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Catat transfer" }));
    expect(await within(dialog).findByText(PESAN_MIRIP_REKENING)).toBeTruthy();
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    expect(catatTransfer).not.toHaveBeenCalled();
    fireEvent.change(isian, { target: { value: "TRF-270305-0042" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Catat transfer" }));
    expect(await within(dialog).findByText(/Nominal transfer harus sama dengan nominal refund/)).toBeTruthy();
  });

  test("Catat transfer manual ditolak 3232: judul dan pesan jelas, daftar dimuat ulang", async () => {
    const klien = klienUji({
      daftarRefund: vi.fn(() => ok({ item: [cek], berikutnya: null })),
      catatTransfer: vi.fn(() => gagal(409, amplopGalat(RC.refundSudahDikirimPenyedia))),
    });
    render(<TindakLanjutRefund csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: "Catat transfer manual refund RS-270302-8P3N4R" }));
    const dialog = screen.getByRole("dialog", { name: "Catat transfer manual" });
    fireEvent.change(within(dialog).getByLabelText("Nomor referensi transfer"), { target: { value: "TRF-270305-0042" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Catat transfer" }));
    expect(await within(dialog).findByText("Refund sudah dikirim ke payment gateway")).toBeTruthy();
    expect(within(dialog).getByText(/supaya dana tidak dikembalikan dua kali/)).toBeTruthy();
    await waitFor(() => {
      expect(klien.daftarRefund).toHaveBeenCalledTimes(2);
    });
  });

  test("antrean kosong dan galat 403 tampil dengan pesan dari kode", async () => {
    render(<TindakLanjutRefund csrfToken="c" klien={klienUji({ daftarRefund: vi.fn(() => ok({ item: [], berikutnya: null }))})} />);
    expect(await screen.findByText("Tidak ada refund yang perlu ditindaklanjuti")).toBeTruthy();
    cleanup();
    render(<TindakLanjutRefund csrfToken="c" klien={klienUji({ daftarRefund: vi.fn(() => gagal(403, amplopGalat(RC.tidakDiizinkan))) })} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeTruthy();
  });
});

describe("layar kewajiban rekanan", () => {
  test("tabel Terbuka: rekanan, pesanan, penyebab, status refund, nominal; Tandai lunas dengan rujukan bukti", async () => {
    const daftarKewajiban = vi
      .fn<KlienTindakLanjut["daftarKewajiban"]>()
      .mockReturnValueOnce(ok({ item: [kewajiban()], berikutnya: null }))
      .mockReturnValue(ok({ item: [], berikutnya: null }));
    const klien = klienUji({ daftarKewajiban });
    const { container } = render(<DaftarKewajibanRekanan csrfToken="c" klien={klien} />);
    const tabel = await screen.findByRole("table", { name: "Kewajiban rekanan terbuka, paling lama di atas" });
    expect(daftarKewajiban).toHaveBeenCalledWith("open", null);
    expect(within(tabel).getAllByText("Penyebab rekanan").length).toBeGreaterThan(0);
    expect(within(tabel).getAllByText("Berhasil").length).toBeGreaterThan(0);
    expect(within(tabel).getAllByText("Rp100.000").length).toBeGreaterThan(0);
    periksaTabelRingkas(tabel, {
      tetap: ["Rekanan", "Status", "Aksi"],
      sembunyi: ["Dicatat (WIB)", "Penyebab", "Status refund pasien", "Nominal"],
      label: ["Nominal", "Penyebab", "Refund pasien", "Dicatat"],
      aksiBawah: true,
    });
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Tandai lunas kewajiban Klinik Sehat Sentosa RS-270301-7K2M9Q" }));
    const dialog = screen.getByRole("dialog", { name: "Tandai kewajiban lunas" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tandai lunas" }));
    expect(await within(dialog).findByText(/Isi nomor referensi bukti/)).toBeTruthy();
    expect(klien.tandaiLunas).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Rujukan bukti pelunasan"), { target: { value: "PLN-270310-0007" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tandai lunas" }));
    expect(await screen.findByText("Kewajiban Klinik Sehat Sentosa untuk RS-270301-7K2M9Q Selesai.")).toBeTruthy();
    expect(klien.tandaiLunas).toHaveBeenCalledWith("0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", "PLN-270310-0007");
    expect(await screen.findByText("Tidak ada kewajiban terbuka")).toBeTruthy();
  });

  test("saringan Selesai: rujukan bukti tampil, tanpa tombol; 3005 saat menandai tampil jelas", async () => {
    const selesai = kewajiban({ status: "settled", evidence_reference: "PLN-270310-0007", status_changed_at: "2027-03-05T02:00:00Z" });
    const daftarKewajiban = vi.fn<KlienTindakLanjut["daftarKewajiban"]>((s) => (s === "settled" ? ok({ item: [selesai], berikutnya: null }) : ok({ item: [kewajiban()], berikutnya: null })));
    const klien = klienUji({ daftarKewajiban, tandaiLunas: vi.fn(() => gagal(409, amplopGalat(RC.konflikStatus))) });
    render(<DaftarKewajibanRekanan csrfToken="c" klien={klien} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Tandai lunas kewajiban/ }));
    const dialog = screen.getByRole("dialog", { name: "Tandai kewajiban lunas" });
    fireEvent.change(within(dialog).getByLabelText("Rujukan bukti pelunasan"), { target: { value: "PLN-270310-0008" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tandai lunas" }));
    expect(await within(dialog).findByText("Status sudah berubah")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    fireEvent.click(screen.getByRole("button", { name: "Selesai" }));
    const tabel = await screen.findByRole("table", { name: "Kewajiban rekanan selesai, paling lama di atas" });
    expect(within(tabel).getAllByText("PLN-270310-0007").length).toBeGreaterThan(0);
    expect(within(tabel).queryByRole("button")).toBeNull();
  });
});
