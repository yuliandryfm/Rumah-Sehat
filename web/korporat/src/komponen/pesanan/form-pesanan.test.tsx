import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { ButirKatalog, KlienKatalog } from "../../lib/katalog/klien.ts";
import {
  buatKlienPesanan,
  type DetailPesanan,
  type GagalPesanan,
  type IsianPesanan,
  type KlienPesanan,
  type RingkasanHarga,
} from "../../lib/pesanan/klien.ts";
import { TEKS_SYARAT_PEMESANAN, labelBarisPajak, ruteBuatPesanan, teksTarif } from "../../lib/pesanan/model.ts";
import { DetailPesanan as Detail } from "./DetailPesanan.tsx";
import { FormPesanan, PESAN_WAJIB_SETUJU } from "./FormPesanan.tsx";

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

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

const PAKET = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PESANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

const butir = (o: Partial<ButirKatalog> = {}): ButirKatalog => ({
  catalog_item_id: PAKET,
  package_kind: "mass_mcu",
  service_name: "Paket MCU dasar",
  service_description: "Pemeriksaan fisik dan lab dasar",
  partner_name: "Klinik Sehat Sentosa",
  partner_city: "Jakarta Selatan",
  partner_province: "DKI Jakarta",
  onsite_available: true,
  unit_price_idr: 110_000,
  min_participants: 10,
  max_participants: 50,
  ...o,
});

const ringkasan = (o: Partial<RingkasanHarga> = {}): RingkasanHarga => ({
  quote_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  quote_version: "a".repeat(64),
  priced_at: "2026-12-06T03:00:00Z",
  catalog_item_id: PAKET,
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  onsite_address: null,
  participant_count: 8,
  min_participants: 10,
  max_participants: 50,
  billed_participants: 10,
  billed_at_minimum: true,
  unit_price_idr: 110_000,
  subtotal_idr: 1_100_000,
  tax_treatment: "taxable",
  tax_rate_bp: 1_100,
  tax_base_idr: 1_100_000,
  tax_idr: 121_000,
  total_idr: 1_221_000,
  ...o,
});

const detail = (o: Partial<DetailPesanan> = {}): DetailPesanan => ({
  corporate_order_id: PESANAN,
  created_at: "2026-12-06T03:00:00Z",
  status: "awaiting_payment",
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  onsite_address: null,
  participant_count: 8,
  price: {
    priced_at: "2026-12-06T03:00:00Z",
    unit_price_idr: 110_000,
    min_participants: 10,
    billed_participants: 10,
    subtotal_idr: 1_100_000,
    tax_treatment: "taxable",
    tax_rate_bp: 1_100,
    tax_base_idr: 1_100_000,
    tax_idr: 121_000,
    total_idr: 1_221_000,
  },
  status_history: [{ status: "awaiting_payment", changed_at: "2026-12-06T03:00:00Z" }],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string | null, pesan: string, isian: Record<string, string> = {}): Promise<GagalPesanan> =>
  Promise.resolve({ ok: false, status, kode, pesan, isian });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const katalog = (items: readonly ButirKatalog[] = [butir()]): KlienKatalog => ({ daftar: () => ok(items) });
const pesanan = (o: Partial<KlienPesanan>): KlienPesanan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  ringkas: tidakDipakai,
  konfirmasi: tidakDipakai,
  ...o,
});

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model pesanan: tarif dan rute", () => {
  test("tarif dari basis poin tanpa pembulatan tebakan; baris pajak bebas PPN", () => {
    expect([teksTarif(1_100), teksTarif(1_150), teksTarif(1_105), teksTarif(0)]).toEqual(["11%", "11,5%", "11,05%", "0%"]);
    expect(labelBarisPajak("taxable", 1_100)).toBe("Pajak PPN (11%)");
    expect(labelBarisPajak("exempt", 1_100)).toBe("Pajak PPN (bebas PPN)");
  });
  test("negatif: rute pesan paket meng-encode ID", () => {
    expect(ruteBuatPesanan(PAKET)).toBe(`/pesanan/baru?paket=${PAKET}`);
    expect(ruteBuatPesanan("a&b=../x")).toBe("/pesanan/baru?paket=a%26b%3D..%2Fx");
  });
});

describe("klien pesanan: ringkasan dan konfirmasi", () => {
  const isian: IsianPesanan = { catalog_item_id: PAKET, location_kind: "partner_site", onsite_address: null, participant_count: 8 };

  test("ringkasan dan konfirmasi lewat BFF; konfirmasi mengirim isian yang sama + quote_id/quote_version; 201 = baru, 200 = kiriman ulang", async () => {
    const dipanggil: { jalur: string; badan: unknown; csrf: string | null }[] = [];
    let status = 201;
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      dipanggil.push({ jalur: `${r.method} ${u.pathname}`, badan: await r.json(), csrf: r.headers.get("x-csrf-token") });
      if (u.pathname.endsWith("/order-quotes")) return json(200, amplop(ringkasan()));
      return json(status, amplop(detail()));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const q = await k.ringkas(isian);
    expect(q.ok && q.data.total_idr).toBe(1_221_000);
    const c = await k.konfirmasi(ringkasan(), isian);
    expect(c.ok && c.data.baru).toBe(true);
    status = 200;
    const ulang = await k.konfirmasi(ringkasan(), isian);
    expect(ulang.ok && ulang.data).toMatchObject({ baru: false, pesanan: { corporate_order_id: PESANAN } });
    expect(dipanggil[0]).toEqual({ jalur: "POST /bff/v1/corporate/order-quotes", badan: isian, csrf: "c" });
    expect(dipanggil[1]).toEqual({
      jalur: "POST /bff/v1/corporate/orders",
      badan: { ...isian, quote_id: ringkasan().quote_id, quote_version: ringkasan().quote_version },
      csrf: "c",
    });
  });
  test("negatif: 409 per kode, 422 per isian, 404, dan galat jaringan menjadi galat terkendali tanpa isi mentah", async () => {
    const opsi = (f: () => Promise<Response>) => ({ fetch: f, basis: "http://bff.invalid/bff" });
    const pada = (status: number, badan: unknown) => buatKlienPesanan("c", opsi(() => json(status, badan)));
    expect(await pada(409, amplopGalat(RC.pesananMelebihiMaksimal, undefined, "<b>mentah</b>")).ringkas(isian)).toMatchObject({
      ok: false,
      kode: "3121",
      pesan: "Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak.",
    });
    expect(await pada(409, amplopGalat(RC.pesananTarifPajakBelumDiatur)).ringkas(isian)).toMatchObject({ kode: "3122" });
    expect(await pada(409, amplopGalat(RC.pesananRingkasanBerubah)).konfirmasi(ringkasan(), isian)).toMatchObject({ kode: "3123" });
    expect(await pada(409, amplopGalat(RC.kunciIdempotensiDipakai)).konfirmasi(ringkasan(), isian)).toMatchObject({ kode: "3006" });
    expect(
      await pada(422, amplopGalat(RC.dataTidakValid, [{ field: "onsite_address", message: "Alamat wajib diisi", code: "required" }])).ringkas(isian),
    ).toMatchObject({ status: 422, pesan: "Periksa isian yang ditandai lalu coba lagi.", isian: { onsite_address: "Alamat wajib diisi" } });
    expect(await pada(404, amplopGalat(RC.tidakDitemukan)).ringkas(isian)).toMatchObject({
      pesan: "Paket ini tidak tersedia lagi. Pilih paket lain dari katalog.",
      isian: {},
    });
    expect(await buatKlienPesanan("c", opsi(() => Promise.reject(new Error("x")))).konfirmasi(ringkasan(), isian)).toMatchObject({
      ok: false,
      status: 503,
      isian: {},
    });
  });
});

const setujuiSyarat = async () => {
  fireEvent.click(await screen.findByRole("checkbox", { name: TEKS_SYARAT_PEMESANAN }));
};

const isiJumlah = async (n: string) => {
  fireEvent.change(await screen.findByLabelText("Jumlah peserta"), { target: { value: n } });
};

describe("FormPesanan", () => {
  test("lokasi hanya pilihan yang tersedia; on-site meminta alamat; validasi lokal tanpa memanggil server", async () => {
    const ringkas = vi.fn(() => ok(ringkasan()));
    const { unmount } = render(
      <FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={katalog([butir({ onsite_available: false })])} klienPesanan={pesanan({ ringkas })} />,
    );
    const lokasi = await screen.findByRole("group", { name: "Lokasi pelaksanaan" });
    expect(within(lokasi).getAllByRole("radio")).toHaveLength(1);
    expect(within(lokasi).getByRole("radio", { name: /Di klinik\/lab rekanan: Klinik Sehat Sentosa, Jakarta Selatan/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    expect(await screen.findByText("Isi jumlah peserta dengan angka bulat minimal 1.")).toBeTruthy();
    await isiJumlah("2,5");
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    expect(ringkas).not.toHaveBeenCalled();
    unmount();

    render(<FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas })} />);
    fireEvent.click(await screen.findByRole("radio", { name: "Di kantor perusahaan (on-site)" }));
    await isiJumlah("8");
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    expect(await screen.findByText("Isi alamat pelaksanaan di kantor perusahaan.")).toBeTruthy();
    expect(ringkas).not.toHaveBeenCalled();
  });

  test("ringkasan dari server: rincian harga dengan baris Pajak PPN terpisah, peringatan minimum, harga dikunci; tanpa margin", async () => {
    const ringkas = vi.fn((isian: IsianPesanan) => ok(ringkasan({ location_kind: isian.location_kind, onsite_address: isian.onsite_address ?? null })));
    render(<FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas })} />);
    fireEvent.click(await screen.findByRole("radio", { name: "Di kantor perusahaan (on-site)" }));
    fireEvent.change(screen.getByLabelText("Alamat pelaksanaan"), { target: { value: "Jl. Kantor 1" } });
    await isiJumlah("8");
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    const tabel = await screen.findByRole("table", { name: "Rincian harga pesanan" });
    expect(ringkas).toHaveBeenCalledWith({ catalog_item_id: PAKET, location_kind: "onsite", onsite_address: "Jl. Kantor 1", participant_count: 8 });
    expect(within(tabel).getAllByRole("row").map((r) => r.textContent)).toEqual([
      "Harga per pesertaRp110.000",
      "Jumlah ditagih10 orang",
      "SubtotalRp1.100.000",
      "Pajak PPN (11%)Rp121.000",
      "TotalRp1.221.000",
    ]);
    expect(screen.getByText("Ditagih sebanyak peserta minimum")).toBeTruthy();
    expect(screen.getByText("Harga dikunci saat Anda mengonfirmasi.")).toBeTruthy();
    expect(screen.getByText("Jl. Kantor 1")).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/margin/i);
    await waitFor(() => { expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name: "Ringkasan pesanan" })); });
  });

  test("konfirmasi: tombol terkunci 'Memproses...' sehingga klik ganda hanya satu permintaan, lalu ke layar KR-24 pesanan dibuat (TD-382)", async () => {
    let selesai: (v: { ok: true; data: { pesanan: DetailPesanan; baru: boolean } }) => void = () => undefined;
    const konfirmasi = vi.fn(
      () => new Promise<{ ok: true; data: { pesanan: DetailPesanan; baru: boolean } }>((r) => { selesai = r; }),
    );
    const arahkan = vi.fn();
    render(
      <FormPesanan csrfToken="c" paketId={PAKET} arahkan={arahkan} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas: () => ok(ringkasan()), konfirmasi })} />,
    );
    await isiJumlah("8");
    fireEvent.click(await screen.findByRole("button", { name: "Lihat ringkasan" }));
    const tombol = await screen.findByRole("button", { name: "Konfirmasi pesanan dan terbitkan invoice" });
    // Fokus ke judul ringkasan dipindah di efek pasif setelah render; tunggu dulu agar tidak menimpa fokus ke kotak centang.
    await waitFor(() => { expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name: "Ringkasan pesanan" })); });
    // Syarat wajib dicentang (KEPUTUSAN-1224), tetapi tombol utama tidak dinonaktifkan untuk validasi (KEPUTUSAN-168,
    // KEPUTUSAN-1440): klik tanpa centang tidak mengirim apa pun, galat tampil di kotak centang, dan fokus pindah ke sana.
    expect((tombol as HTMLButtonElement).disabled).toBe(false);
    const kotak = screen.getByRole("checkbox", { name: TEKS_SYARAT_PEMESANAN });
    expect(kotak).toHaveProperty("checked", false);
    fireEvent.click(tombol);
    expect(konfirmasi).not.toHaveBeenCalled();
    expect(kotak.getAttribute("aria-invalid")).toBe("true");
    expect(document.getElementById(kotak.getAttribute("aria-describedby") ?? "")?.textContent).toContain(PESAN_WAJIB_SETUJU);
    expect(document.activeElement).toBe(kotak);
    await setujuiSyarat();
    expect(kotak.hasAttribute("aria-invalid")).toBe(false);
    expect(screen.queryByText(PESAN_WAJIB_SETUJU)).toBeNull();
    fireEvent.click(tombol);
    fireEvent.click(tombol);
    expect(konfirmasi).toHaveBeenCalledTimes(1);
    expect(tombol.textContent).toContain("Memproses...");
    selesai({ ok: true, data: { pesanan: detail(), baru: true } });
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith(`/pesanan/${PESANAN}/dibuat`); });
  });

  test("kiriman ulang yang mengembalikan pesanan yang sama (200, KU-05) ke detail pesanan, bukan layar pesanan dibuat", async () => {
    const arahkan = vi.fn();
    const konfirmasi = vi.fn(() => ok({ pesanan: detail(), baru: false }));
    render(<FormPesanan csrfToken="c" paketId={PAKET} arahkan={arahkan} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas: () => ok(ringkasan()), konfirmasi })} />);
    await isiJumlah("8");
    fireEvent.click(await screen.findByRole("button", { name: "Lihat ringkasan" }));
    await setujuiSyarat();
    fireEvent.click(await screen.findByRole("button", { name: /Konfirmasi pesanan/ }));
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith(`/pesanan/${PESANAN}`); });
  });

  test("negatif: harga berubah (3123) memuat ringkasan terbaru dan wajib dikonfirmasi ulang; konfirmasi kedua memakai ringkasan baru", async () => {
    const terbaru = ringkasan({ quote_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e", quote_version: "b".repeat(64), unit_price_idr: 120_000, subtotal_idr: 1_200_000, tax_base_idr: 1_200_000, tax_idr: 132_000, total_idr: 1_332_000 });
    const ringkas = vi.fn().mockReturnValueOnce(ok(ringkasan())).mockReturnValueOnce(ok(terbaru));
    const konfirmasi = vi
      .fn()
      .mockReturnValueOnce(gagal(409, RC.pesananRingkasanBerubah, "Harga atau ketersediaan paket berubah."))
      .mockReturnValueOnce(ok({ pesanan: detail(), baru: true }));
    const arahkan = vi.fn();
    render(<FormPesanan csrfToken="c" paketId={PAKET} arahkan={arahkan} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas, konfirmasi })} />);
    await isiJumlah("8");
    fireEvent.click(await screen.findByRole("button", { name: "Lihat ringkasan" }));
    await setujuiSyarat();
    fireEvent.click(await screen.findByRole("button", { name: /Konfirmasi pesanan/ }));
    expect(await screen.findByText("Harga atau ketersediaan paket berubah")).toBeTruthy();
    expect(screen.getByText("Rp1.332.000")).toBeTruthy();
    expect(arahkan).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /Konfirmasi pesanan/ }));
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith(`/pesanan/${PESANAN}/dibuat`); });
    expect(konfirmasi.mock.calls[1]?.[0]).toMatchObject({ quote_id: terbaru.quote_id, quote_version: terbaru.quote_version });
  });

  test("negatif: melebihi maksimal (3121), tarif belum diatur (3122), dan galat per isian dari server tampil tanpa ringkasan", async () => {
    const ringkas = vi
      .fn()
      .mockReturnValueOnce(gagal(409, RC.pesananMelebihiMaksimal, "Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak."))
      .mockReturnValueOnce(gagal(409, RC.pesananTarifPajakBelumDiatur, "Pesanan belum dapat dibuat karena tarif pajak belum diatur. Hubungi kami."))
      .mockReturnValueOnce(gagal(422, RC.dataTidakValid, "Periksa isian yang ditandai lalu coba lagi.", { participant_count: "Jumlah peserta 1-100.000" }));
    render(<FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas })} />);
    await isiJumlah("51");
    fireEvent.click(await screen.findByRole("button", { name: "Lihat ringkasan" }));
    expect(await screen.findByText(/melebihi maksimal paket/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    expect(await screen.findByText(/tarif pajak belum diatur/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    expect(await screen.findByText("Jumlah peserta 1-100.000")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("negatif: paket yang tidak ada di katalog perusahaan tampil 'Data tidak ditemukan'; 403 tampil layar akses", async () => {
    const { unmount } = render(<FormPesanan csrfToken="c" paketId="" klienKatalog={katalog()} klienPesanan={pesanan({})} />);
    expect(await screen.findByRole("heading", { name: "Data tidak ditemukan" })).toBeTruthy();
    unmount();
    const ditolak: KlienKatalog = { daftar: () => Promise.resolve({ ok: false, status: 403, kode: RC.tidakDiizinkan, pesan: "x" }) };
    render(<FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={ditolak} klienPesanan={pesanan({})} />);
    expect(await screen.findByText("Perusahaan Anda belum aktif")).toBeTruthy();
  });

  test("aksesibilitas: isian dan ringkasan tanpa pelanggaran", async () => {
    const { container } = render(
      <FormPesanan csrfToken="c" paketId={PAKET} klienKatalog={katalog()} klienPesanan={pesanan({ ringkas: () => ok(ringkasan()) })} />,
      dalamMain,
    );
    await screen.findByRole("group", { name: "Lokasi pelaksanaan" });
    expect(await pelanggaranA11y(container)).toEqual([]);
    await isiJumlah("8");
    fireEvent.click(screen.getByRole("button", { name: "Lihat ringkasan" }));
    await screen.findByRole("table", { name: "Rincian harga pesanan" });
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});

describe("DetailPesanan: harga terkunci", () => {
  test("rincian harga terkunci tampil dengan baris pajak terpisah; pesanan tanpa harga tidak menampilkan rincian", async () => {
    const { unmount } = render(<Detail csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(detail()) })} />);
    const tabel = await screen.findByRole("table", { name: /Harga terkunci saat konfirmasi/ });
    expect(within(tabel).getAllByRole("row").map((r) => r.textContent)).toEqual([
      "Harga per pesertaRp110.000",
      "Jumlah ditagih10 orang",
      "SubtotalRp1.100.000",
      "Pajak PPN (11%)Rp121.000",
      "TotalRp1.221.000",
    ]);
    unmount();
    render(<Detail csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(detail({ price: null })) })} />);
    await screen.findByRole("heading", { level: 2, name: "Riwayat status" });
    expect(screen.queryByRole("heading", { name: "Rincian harga" })).toBeNull();
  });
});
