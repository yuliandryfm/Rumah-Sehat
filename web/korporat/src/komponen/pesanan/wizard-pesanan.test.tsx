import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { Grup, KlienGrup } from "../../lib/grup/klien.ts";
import { galat } from "../../lib/hr/klien.ts";
import type { ButirKatalog, KlienKatalog } from "../../lib/katalog/klien.ts";
import {
  buatKlienPesanan,
  type DetailPesanan,
  type GagalPesanan,
  type IsianPesanan,
  type IsianPratinjau,
  type KlienPesanan,
  type PratinjauPeserta,
  type RingkasanHarga,
} from "../../lib/pesanan/klien.ts";
import { RUTE_BUAT_PESANAN, TEKS_SYARAT_PEMESANAN, labelBarisPajak, labelPpnPihak, ruteBuatPesanan, rutePesertaPesanan, teksTarif } from "../../lib/pesanan/model.ts";
import { DetailPesanan as Detail } from "./DetailPesanan.tsx";
import { PesertaPesanan } from "./PesertaPesanan.tsx";
import { PESAN_DI_ATAS_MAKSIMUM, PESAN_PENGGANTI_GAGAL, PESAN_PILIH_PAKET, PESAN_WAJIB_SETUJU, WizardPesanan } from "./WizardPesanan.tsx";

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

/** Pasangan label=isi ringkasan ponsel di satu baris (TD-1140). */
const ringkasPonsel = (baris: Element): string[] =>
  [...baris.querySelectorAll(".rs-ringkas-ponsel > div")].map((d) => `${d.querySelector("dt")?.textContent ?? ""}=${d.querySelector("dd")?.textContent ?? ""}`);

const PAKET = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PESANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const GRUP_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31";
const GRUP_KOSONG = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a32";
const SIDIK = "b".repeat(64);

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

const grup = (id: string, name: string, member_count: number): Grup => ({
  corporate_participant_group_id: id,
  name,
  member_count,
  created_at: "2026-12-01T03:00:00Z",
  updated_at: "2026-12-01T03:00:00Z",
  version: 1,
});

const pratinjau = (o: Partial<PratinjauPeserta> = {}): PratinjauPeserta => ({
  participant_set_version: SIDIK,
  participant_count: 8,
  min_participants: 10,
  max_participants: 50,
  count_status: "below_minimum",
  groups: [],
  items: [
    { corporate_participant_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b01", full_name: "Budi Santoso", email_masked: "b***@contoh.co.id", phone_masked: "****7788", group_names: ["Keuangan"] },
    { corporate_participant_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b02", full_name: "Dewi Lestari", email_masked: null, phone_masked: "****2051", group_names: [] },
  ],
  next_cursor: null,
  has_more: false,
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
  participant_set_version: SIDIK,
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
  issuer_name: "PT Klinik Sehat Sentosa",
  partner_unit_price_idr: 100_000,
  platform_fee_unit_idr: 10_000,
  partner_tax: { status: "charged", tax_base_idr: 1_000_000, tax_idr: 110_000 },
  platform_tax: { status: "charged", tax_base_idr: 100_000, tax_idr: 11_000 },
  ...o,
});

const detail = (o: Partial<DetailPesanan> = {}): DetailPesanan => ({
  corporate_order_id: PESANAN,
  catalog_item_id: PAKET,
  created_at: "2026-12-06T03:00:00Z",
  status: "awaiting_payment",
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  onsite_address: null,
  participant_count: 8,
  participant_selection: { kind: "groups", groups: [{ corporate_participant_group_id: GRUP_A, name: "Keuangan" }] },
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
  schedule_changes: [],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string | null, pesan: string, isian: Record<string, string> = {}): Promise<GagalPesanan> =>
  Promise.resolve({ ok: false, status, kode, pesan, isian });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const katalog = (items: readonly ButirKatalog[] = [butir()]): KlienKatalog => ({
  daftar: () => ok(items),
  gambar: () => Promise.resolve(galat(404, null)),
});
const klienGrup = (items: readonly Grup[] = [grup(GRUP_A, "Keuangan", 8), grup(GRUP_KOSONG, "Magang", 0)]): KlienGrup => ({
  daftar: () => ok({ items, hasMore: false, nextCursor: null }),
  detail: tidakDipakai,
  buat: tidakDipakai,
  gantiNama: tidakDipakai,
  hapus: tidakDipakai,
  anggota: tidakDipakai,
  tambahAnggota: tidakDipakai,
  keluarkanAnggota: tidakDipakai,
});
const pesanan = (o: Partial<KlienPesanan>): KlienPesanan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  ringkas: tidakDipakai,
  konfirmasi: tidakDipakai,
  pratinjau: tidakDipakai,
  peserta: tidakDipakai,
  batalkan: tidakDipakai,
  kirimUlangUndangan: tidakDipakai,
  kehadiran: tidakDipakai,
  unduhKehadiran: tidakDipakai,
  ringkasanHasil: tidakDipakai,
  ringkasanHasilPeserta: tidakDipakai,
  unduhRingkasanHasil: tidakDipakai,
  ...o,
});

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

/** Wizard dengan paket dari katalog (`?paket=`), langsung di langkah 2. */
function renderWizard(api: KlienPesanan, o: { paketId?: string; items?: readonly ButirKatalog[]; arahkan?: (u: string) => void } = {}) {
  return render(
    <WizardPesanan
      csrfToken="c"
      paketId={o.paketId ?? PAKET}
      klienKatalog={katalog(o.items)}
      klienPesanan={api}
      klienGrup={klienGrup()}
      {...(o.arahkan === undefined ? {} : { arahkan: o.arahkan })}
    />,
    dalamMain,
  );
}

const judulLangkah = (nama: string) => screen.findByRole("heading", { level: 2, name: nama });
const lanjut = (nama: string) => {
  fireEvent.click(screen.getByRole("button", { name: nama }));
};

describe("model dan klien pesanan (CR-051 P4)", () => {
  test("rute wizard dan tab peserta meng-encode ID; tarif dari basis poin", () => {
    expect(RUTE_BUAT_PESANAN).toBe("/pesanan/baru");
    expect(ruteBuatPesanan("a/b?c")).toBe("/pesanan/baru?paket=a%2Fb%3Fc");
    expect(rutePesertaPesanan("a/b")).toBe("/pesanan/a%2Fb/peserta");
    expect(teksTarif(1_100)).toBe("11%");
    expect(labelBarisPajak("exempt", 1_100)).toBe("Pajak PPN (bebas PPN)");
    expect(labelPpnPihak("klinik", "charged", 1_100)).toBe("PPN klinik (11%)");
    expect(labelPpnPihak("klinik", "not_charged", 1_100)).toBe("PPN klinik (tidak dikenakan)");
    expect(labelPpnPihak("ruang_sehat", "not_charged", 1_100)).toBe("PPN Ruang Sehat (tidak dikenakan)");
  });

  test("pratinjau POST ke BFF dengan pilihan grup; peserta pesanan GET berhalaman; 3131 menjadi pesan terkendali", async () => {
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      if (u.pathname.endsWith("/order-participant-previews")) return json(200, amplop(pratinjau()));
      if (u.pathname.endsWith("/participants")) return json(200, amplop({ items: [], next_cursor: null, has_more: false }));
      return json(409, amplopGalat(RC.pesananPesertaBerubah, undefined, "<b>mentah</b>"));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const isian: IsianPratinjau = { catalog_item_id: PAKET, participant_group_ids: [GRUP_A], limit: 50 };
    expect(await k.pratinjau(isian)).toMatchObject({ ok: true, data: { participant_set_version: SIDIK } });
    const r1 = f.mock.calls[0]?.[0];
    expect(r1?.method).toBe("POST");
    expect(r1?.headers.get("x-csrf-token")).toBe("c");
    expect(await r1?.json()).toEqual(isian);
    expect(await k.peserta(PESANAN, "kursor")).toMatchObject({ ok: true, data: { items: [] } });
    const u2 = new URL(f.mock.calls[1]?.[0].url ?? "");
    expect(u2.pathname).toBe(`/bff/v1/corporate/orders/${PESANAN}/participants`);
    expect(u2.searchParams.get("cursor")).toBe("kursor");
    const isianPesanan: IsianPesanan = {
      catalog_item_id: PAKET,
      location_kind: "partner_site",
      all_participants: true,
      participant_set_version: SIDIK,
    };
    const g = await k.ringkas(isianPesanan);
    expect(g).toMatchObject({ ok: false, status: 409, kode: "3131" });
    expect(JSON.stringify(g)).not.toContain("mentah");
  });
});

describe("WizardPesanan", () => {
  test("tanpa paket: langkah 1 kartu paket dengan seni layanan; Lanjut tanpa pilihan menampilkan galat; Pilih layanan ke langkah 2", async () => {
    const { container } = renderWizard(pesanan({}), { paketId: "" });
    expect(await judulLangkah("Pilih layanan")).toBeTruthy();
    expect(container.querySelector(".kp-kartu-paket__media .kp-seni-layanan")).not.toBeNull();
    expect(screen.getByRole("list", { name: "Langkah pembuatan pesanan" }).textContent).toContain("Layanan");
    lanjut("Lanjut ke lokasi");
    expect(screen.getByText(PESAN_PILIH_PAKET)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Pilih layanan Paket MCU dasar di Klinik Sehat Sentosa" }));
    expect(await judulLangkah("Lokasi pelaksanaan")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("CR-056: filter provider dan jenis dikombinasikan; jumlah hasil diumumkan; kosong punya reset; kartu menampilkan provider", async () => {
    const items = [
      butir(),
      butir({ catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a91", package_kind: "mass_lab", service_name: "Panel lab dasar", partner_name: "Lab Uji Nusantara", partner_city: "Bandung", partner_province: "Jawa Barat" }),
      butir({ catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a92", package_kind: "mass_vaccination", service_name: "Vaksin influenza", partner_name: "Klinik Sehat Sentosa" }),
    ];
    const { container } = renderWizard(pesanan({}), { paketId: "", items });
    await judulLangkah("Pilih layanan");
    const grupFilter = screen.getByRole("group", { name: "Saring layanan" });
    const status = within(grupFilter).getByRole("status");
    expect(status.textContent).toContain("Menampilkan 3 dari 3 layanan.");
    // Kartu menampilkan provider dan kota.
    const kartu = screen.getByRole("article", { name: "Panel lab dasar" });
    expect(within(kartu).getByText("Lab Uji Nusantara")).toBeTruthy();
    expect(within(kartu).getByText("Bandung, Jawa Barat")).toBeTruthy();
    // Provider.
    const pilihProvider = within(grupFilter).getByRole("combobox", { name: "Provider" });
    expect(pilihProvider.tagName).toBe("BUTTON");
    expect(pilihProvider.getAttribute("aria-expanded")).toBe("false");
    fireEvent.keyDown(pilihProvider, { key: "ArrowDown" });
    expect(pilihProvider.getAttribute("aria-expanded")).toBe("true");
    fireEvent.keyDown(pilihProvider, { key: "Escape" });
    expect(pilihProvider.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(pilihProvider);
    fireEvent.click(screen.getByRole("option", { name: "Klinik Sehat Sentosa" }));
    expect(status.textContent).toContain("Menampilkan 2 dari 3 layanan.");
    expect(screen.queryByRole("article", { name: "Panel lab dasar" })).toBeNull();
    // Kombinasi provider + jenis.
    const tombolVaksin = within(grupFilter).getByRole("button", { name: "Vaksinasi" });
    fireEvent.click(tombolVaksin);
    expect(tombolVaksin.getAttribute("aria-pressed")).toBe("true");
    expect(status.textContent).toContain("Menampilkan 1 dari 3 layanan.");
    expect(screen.getByRole("article", { name: "Vaksin influenza" })).toBeTruthy();
    // Kombinasi tanpa hasil: keadaan kosong dengan reset.
    fireEvent.click(within(grupFilter).getByRole("button", { name: "Pemeriksaan lab" }));
    expect(status.textContent).toContain("Tidak ada layanan yang cocok.");
    expect(screen.getByText("Tidak ada layanan yang cocok", { selector: "h3" })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan semua layanan" }));
    expect(status.textContent).toContain("Menampilkan 3 dari 3 layanan.");
    expect(within(grupFilter).getByRole("button", { name: "Semua" }).getAttribute("aria-pressed")).toBe("true");
    expect(within(grupFilter).getByRole("combobox", { name: "Provider" }).textContent).toBe("Semua provider");
  });

  test("negatif: paket dari tautan yang tidak ada tetap di langkah 1 dengan pemberitahuan", async () => {
    renderWizard(pesanan({}), { paketId: "0193a1b2-c3d4-7e5f-8a6b-000000000000" });
    expect(await screen.findByText("Layanan dari tautan tidak tersedia")).toBeTruthy();
    expect(screen.getByRole("heading", { level: 2, name: "Pilih layanan" })).toBeTruthy();
  });

  test("paket dari katalog membuka langkah 2; on-site wajib alamat; isian tetap saat Kembali", async () => {
    renderWizard(pesanan({ pratinjau: () => ok(pratinjau()) }));
    expect(await judulLangkah("Lokasi pelaksanaan")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Di kantor perusahaan (on-site)", { exact: false }));
    lanjut("Lanjut ke peserta");
    expect(screen.getByText("Isi alamat pelaksanaan di kantor perusahaan.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Alamat pelaksanaan", { exact: false }), { target: { value: "Jl. Contoh 1" } });
    lanjut("Lanjut ke peserta");
    expect(await judulLangkah("Peserta")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Kembali" }));
    expect(await judulLangkah("Lokasi pelaksanaan")).toBeTruthy();
    expect(screen.getByLabelText<HTMLInputElement>("Alamat pelaksanaan", { exact: false }).value).toBe("Jl. Contoh 1");
  });

  test("langkah 3: bawaan Semua peserta, pratinjau dari server (tersamar, penanda minimum); grup kosong tidak dapat dipilih; pilih grup memuat ulang pratinjau", async () => {
    const pratinjauFn = vi.fn((i: IsianPratinjau) =>
      ok(pratinjau(i.all_participants === true ? {} : { participant_count: 12, count_status: "within_range", groups: [{ corporate_participant_group_id: GRUP_A, name: "Keuangan", member_count: 12 }] })),
    );
    const { container } = renderWizard(pesanan({ pratinjau: pratinjauFn }));
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    expect(pratinjauFn).toHaveBeenLastCalledWith(expect.objectContaining({ catalog_item_id: PAKET, all_participants: true }));
    expect(screen.getByRole<HTMLInputElement>("radio", { name: /Semua peserta/ }).checked).toBe(true);
    expect(screen.getAllByText("Kurang dari minimum layanan").length).toBeGreaterThan(0);
    // Sel Email (desktop) dan ringkasan ponsel di bawah nama (TD-1140, KEPUTUSAN-2220); CSS menampilkan salah satunya.
    expect(screen.getAllByText("b***@contoh.co.id")).toHaveLength(2);
    const tabelPratinjau = screen.getByRole("table", { name: "Pratinjau peserta pesanan" });
    expect(tabelPratinjau.classList.contains("rs-tabel-ringkas")).toBe(true);
    expect(within(tabelPratinjau).getAllByRole("columnheader").filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Nama"]);
    const barisBudi = within(tabelPratinjau).getAllByRole("row").find((r) => r.textContent.includes("Budi Santoso"));
    expect(ringkasPonsel(barisBudi ?? tabelPratinjau).map((r) => r.split("=")[0])).toEqual(["Email", "Nomor HP", "Grup"]);
    const kosong = screen.getByRole<HTMLInputElement>("checkbox", { name: /Magang/ });
    expect(kosong.disabled).toBe(true);
    expect(screen.getByText("0 peserta, tidak dapat dipilih")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /Keuangan/ }));
    await waitFor(() => {
      expect(pratinjauFn).toHaveBeenLastCalledWith(expect.objectContaining({ participant_group_ids: [GRUP_A] }));
    });
    expect((await screen.findAllByText("Sesuai batas layanan")).length).toBeGreaterThan(0);
    expect(screen.getByRole<HTMLInputElement>("radio", { name: /Semua peserta/ }).checked).toBe(false);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("negatif: melebihi maksimum tidak lanjut ke ringkasan dan tidak memanggil server", async () => {
    const ringkas = vi.fn(() => ok(ringkasan()));
    renderWizard(pesanan({ pratinjau: () => ok(pratinjau({ participant_count: 60, count_status: "above_maximum" })), ringkas }));
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    lanjut("Lanjut ke ringkasan");
    expect(screen.getByText(PESAN_DI_ATAS_MAKSIMUM)).toBeTruthy();
    expect(ringkas).not.toHaveBeenCalled();
  });

  test("negatif: pratinjau gagal 3122 (pajak belum lengkap) membuat Lanjut menampilkan galat di atas, tidak diam", async () => {
    const PESAN = "Pesanan belum dapat dibuat karena pengaturan pajak belum lengkap. Hubungi kami";
    const ringkas = vi.fn(() => ok(ringkasan()));
    renderWizard(pesanan({ pratinjau: () => gagal(409, "3122", PESAN), ringkas }));
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Pratinjau peserta tidak dapat dimuat");
    lanjut("Lanjut ke ringkasan");
    const atas = await screen.findByText("Belum dapat melanjutkan");
    expect(atas).toBeTruthy();
    expect(screen.getAllByText(PESAN).length).toBe(2);
    expect(document.activeElement?.textContent).toBe("Peserta");
    expect(ringkas).not.toHaveBeenCalled();
  });

  test("ringkasan memakai sidik pratinjau tanpa jumlah ketik; konfirmasi wajib centang lalu ke layar pesanan dibuat; klik ganda satu permintaan", async () => {
    const ringkas = vi.fn((isian: IsianPesanan) => ok(ringkasan({ catalog_item_id: isian.catalog_item_id })));
    let selesai: (v: { ok: true; data: { pesanan: DetailPesanan; baru: boolean } }) => void = () => undefined;
    const konfirmasi = vi.fn(
      () =>
        new Promise<{ ok: true; data: { pesanan: DetailPesanan; baru: boolean } }>((r) => {
          selesai = r;
        }),
    );
    const arahkan = vi.fn();
    const { container } = renderWizard(pesanan({ pratinjau: () => ok(pratinjau()), ringkas, konfirmasi }), { arahkan });
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    lanjut("Lanjut ke ringkasan");
    expect(await judulLangkah("Ringkasan dan konfirmasi")).toBeTruthy();
    const kirim = ringkas.mock.calls[0]?.[0];
    expect(kirim).toEqual({ catalog_item_id: PAKET, location_kind: "partner_site", onsite_address: null, all_participants: true, participant_set_version: SIDIK });
    expect(kirim).not.toHaveProperty("participant_count");
    const utama = screen.getByRole("heading", { level: 2, name: "Ringkasan dan konfirmasi" }).closest<HTMLElement>(".kp-wizard__utama") ?? document.body;
    expect(within(utama).getByText("Rp1.221.000")).toBeTruthy();
    expect(within(utama).getByText("Ditagih sebanyak peserta minimum")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    const tombol = screen.getByRole("button", { name: "Konfirmasi pesanan dan terbitkan invoice" });
    fireEvent.click(tombol);
    expect(screen.getByText(PESAN_WAJIB_SETUJU)).toBeTruthy();
    expect(konfirmasi).not.toHaveBeenCalled();
    fireEvent.click(screen.getByLabelText(TEKS_SYARAT_PEMESANAN));
    fireEvent.click(tombol);
    fireEvent.click(tombol);
    expect(konfirmasi).toHaveBeenCalledTimes(1);
    selesai({ ok: true, data: { pesanan: detail(), baru: true } });
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith(`/pesanan/${PESANAN}/dibuat`);
    });
  });

  // trace: US-1906 AC1 Q3 = A, US-1926 AC2 (CR-057 Paket 1B): ringkasan merinci harga klinik + biaya platform dan PPN per
  // pihak seperti invoice; penerbit = nama badan klinik; PPN nol selalu dengan alasan
  test("ringkasan merinci harga klinik, biaya platform, dan PPN per pihak dengan penerbit invoice", async () => {
    const ringkas = vi.fn(() =>
      ok(
        ringkasan({
          tax_idr: 11_000,
          total_idr: 1_111_000,
          tax_base_idr: 100_000,
          partner_tax: { status: "not_charged", tax_base_idr: 0, tax_idr: 0 },
        }),
      ),
    );
    renderWizard(pesanan({ pratinjau: () => ok(pratinjau()), ringkas }));
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    lanjut("Lanjut ke ringkasan");
    const tabel = await screen.findByRole("table", { name: "Rincian harga pesanan" });
    expect(within(tabel).getAllByRole("row").map((r) => r.textContent)).toEqual([
      "Harga layanan klinik per pesertaRp100.000",
      "Biaya platform Ruang Sehat per pesertaRp10.000",
      "Harga per pesertaRp110.000",
      "Jumlah ditagih10 orang",
      "SubtotalRp1.100.000",
      "PPN klinik (tidak dikenakan)Rp0",
      "PPN Ruang Sehat (11%)Rp11.000",
      "TotalRp1.111.000",
    ]);
    expect(screen.getByText("PT Klinik Sehat Sentosa")).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/npwp|tax_profile|pkp|dibebaskan/i);
  });

  test("negatif: daftar peserta berubah (3131) saat konfirmasi kembali ke langkah 3 dengan pratinjau terbaru", async () => {
    let versi = 0;
    const pratinjauFn = vi.fn(() => {
      versi += 1;
      return ok(pratinjau(versi === 1 ? {} : { participant_set_version: "c".repeat(64), participant_count: 9 }));
    });
    renderWizard(
      pesanan({
        pratinjau: pratinjauFn,
        ringkas: () => ok(ringkasan()),
        konfirmasi: () => gagal(409, RC.pesananPesertaBerubah, "Daftar peserta berubah"),
      }),
    );
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    lanjut("Lanjut ke ringkasan");
    await judulLangkah("Ringkasan dan konfirmasi");
    fireEvent.click(screen.getByLabelText(TEKS_SYARAT_PEMESANAN));
    fireEvent.click(screen.getByRole("button", { name: "Konfirmasi pesanan dan terbitkan invoice" }));
    expect(await judulLangkah("Peserta")).toBeTruthy();
    expect(await screen.findByText("Daftar peserta berubah")).toBeTruthy();
    await waitFor(() => {
      expect(pratinjauFn).toHaveBeenCalledTimes(2);
    });
  });

  test("negatif: ringkasan 3131 tetap di langkah 3 dan memuat pratinjau terbaru", async () => {
    const pratinjauFn = vi.fn(() => ok(pratinjau()));
    const ringkas = vi.fn(() => gagal(409, RC.pesananPesertaBerubah, "Daftar peserta berubah"));
    renderWizard(pesanan({ pratinjau: pratinjauFn, ringkas }));
    await judulLangkah("Lokasi pelaksanaan");
    lanjut("Lanjut ke peserta");
    await screen.findByText("Budi Santoso");
    lanjut("Lanjut ke ringkasan");
    expect(await screen.findByText("Daftar peserta berubah")).toBeTruthy();
    expect(screen.getByRole("heading", { level: 2, name: "Peserta" })).toBeTruthy();
    await waitFor(() => {
      expect(pratinjauFn).toHaveBeenCalledTimes(2);
    });
  });
});

describe("Detail pesanan: tab Ringkasan dan Peserta", () => {
  test("detail menampilkan tab dan pilihan peserta saat konfirmasi", async () => {
    const { container } = render(<Detail csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(detail()) })} />, dalamMain);
    expect(await screen.findByText("Grup: Keuangan")).toBeTruthy();
    const tab = screen.getByRole("navigation", { name: "Bagian pesanan" });
    expect(within(tab).getByRole("link", { name: "Ringkasan" }).getAttribute("aria-current")).toBe("page");
    expect(within(tab).getByRole("link", { name: "Peserta" }).getAttribute("href")).toBe(`/pesanan/${PESANAN}/peserta`);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("tab Peserta: daftar beku tersamar berhalaman; pesanan lama tanpa daftar tampil kosong; 404 Data tidak ditemukan", async () => {
    const peserta = vi.fn((_: string, cursor?: string) =>
      ok({
        items: [
          cursor === undefined
            ? { corporate_participant_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b01", full_name: "Budi Santoso", email_masked: "b***@contoh.co.id", phone_masked: null, employee_number: "KRY-001", registered: true, invitation: { status: "sent" as const, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: true } }
            : { corporate_participant_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1b02", full_name: "Dewi Lestari", email_masked: null, phone_masked: "****2051", employee_number: null, registered: true, invitation: { status: "accepted" as const, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: false } },
        ],
        hasMore: cursor === undefined,
        nextCursor: cursor === undefined ? "k1" : null,
      }),
    );
    const { container } = render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(detail()), peserta })} />, dalamMain);
    expect(await screen.findByText("Budi Santoso")).toBeTruthy();
    // Sel Email (desktop) dan ringkasan ponsel di bawah nama (KEPUTUSAN-2220); CSS menampilkan salah satunya.
    expect(screen.getAllByText("b***@contoh.co.id")).toHaveLength(2);
    const baris = screen.getByRole("row", { name: /Budi Santoso/ });
    expect([...baris.querySelectorAll(".rs-ringkas-ponsel dt")].map((d) => d.textContent)).toEqual(["Email", "Nomor HP", "Nomor induk"]);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan lebih banyak" }));
    expect(await screen.findByText("Dewi Lestari")).toBeTruthy();
    expect(peserta).toHaveBeenLastCalledWith(PESANAN, "k1");
    cleanup();
    render(
      <PesertaPesanan
        csrfToken="c"
        id={PESANAN}
        klien={pesanan({ detail: () => ok(detail({ participant_selection: null })), peserta: () => ok({ items: [], hasMore: false, nextCursor: null }) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Belum ada daftar peserta")).toBeTruthy();
    cleanup();
    render(
      <PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => gagal(404, RC.tidakDitemukan, "x"), peserta: () => gagal(404, RC.tidakDitemukan, "x") })} />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByText("Budi Santoso")).toBeNull();
  });
});

describe("Tab Peserta: status undangan dan kirim ulang (US-1908)", () => {
  const P1 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c01";
  const P2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c02";
  const P3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c03";
  const items = [
    { corporate_participant_id: P1, full_name: "Andi Wijaya", email_masked: "a***@contoh.co.id", phone_masked: null, employee_number: null, registered: true, invitation: { status: "send_failed" as const, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: true } },
    { corporate_participant_id: P2, full_name: "Budi Santoso", email_masked: "b***@contoh.co.id", phone_masked: null, employee_number: null, registered: true, invitation: { status: "accepted" as const, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: false } },
    { corporate_participant_id: P3, full_name: "Citra Dewi", email_masked: null, phone_masked: "****2051", employee_number: null, registered: true, invitation: { status: "no_email" as const, invited_at: null, expires_at: null, resend_available: false } },
  ];
  const lunas = () => detail({ status: "paid_awaiting_schedule" });
  const halamanPeserta = () => ok({ items, hasMore: false, nextCursor: null });

  test("status bersimbol per peserta; tombol hanya bila dapat dikirim ulang; sukses memperbarui status tanpa data akun pasien", async () => {
    const kirim = vi.fn<KlienPesanan["kirimUlangUndangan"]>(() =>
      ok({ status: "queued" as const, invited_at: "2026-12-09T03:00:00Z", expires_at: "2026-12-12T03:00:00Z", resend_available: false }),
    );
    const { container } = render(
      <PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(lunas()), peserta: halamanPeserta, kirimUlangUndangan: kirim })} />,
      dalamMain,
    );
    expect(await screen.findByText("Gagal kirim")).toBeTruthy();
    expect(screen.getByText("Diterima")).toBeTruthy();
    expect(screen.getByText("Tanpa email")).toBeTruthy();
    expect(screen.getByText("Akun peserta sudah tertaut")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /Kirim ulang untuk/ })).toHaveLength(1);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Kirim ulang untuk Andi Wijaya" }));
    expect(await screen.findByText("Undangan sedang dikirim")).toBeTruthy();
    expect(screen.getByText(/Tautan undangan sebelumnya tidak berlaku lagi/)).toBeTruthy();
    expect(kirim).toHaveBeenCalledWith(PESANAN, P1);
    expect(screen.getByText("Menunggu dikirim")).toBeTruthy();
    expect(screen.queryByText("Gagal kirim")).toBeNull();
    expect(screen.queryByRole("button", { name: /Kirim ulang untuk/ })).toBeNull();
  });

  test("negatif: batas harian (3138) dan status tidak dapat dikirim ulang (3139) menjadi pesan terkendali; status tidak berubah", async () => {
    const kasus = [
      [RC.batasKirimUlangUndangan, 429, "Batas kirim ulang undangan hari ini sudah tercapai"],
      [RC.undanganTidakDapatDikirimUlang, 409, "tidak dapat dikirim ulang saat ini"],
    ] as const;
    for (const [kode, status, teks] of kasus) {
      const fetchBff = vi.fn((r: Request) => (r.method === "POST" ? json(status, amplopGalat(kode, undefined, "<b>mentah</b>")) : json(405, {})));
      const api = buatKlienPesanan("csrf", { fetch: fetchBff as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
      render(
        <PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ detail: () => ok(lunas()), peserta: halamanPeserta, kirimUlangUndangan: (a, b) => api.kirimUlangUndangan(a, b) })} />,
        dalamMain,
      );
      fireEvent.click(await screen.findByRole("button", { name: "Kirim ulang untuk Andi Wijaya" }));
      const alert = await screen.findByText("Undangan tidak dapat dikirim");
      expect(alert).toBeTruthy();
      expect(screen.getByText(new RegExp(teks))).toBeTruthy();
      expect(screen.queryByText("<b>mentah</b>")).toBeNull();
      expect(screen.getByText("Gagal kirim")).toBeTruthy();
      const req = fetchBff.mock.calls[0]?.[0];
      expect(req?.method).toBe("POST");
      expect(new URL(req?.url ?? "http://x").pathname).toBe(`/bff/v1/corporate/orders/${PESANAN}/participants/${P1}/invitation-resends`);
      cleanup();
    }
  });
});

describe("Pesanan pengganti (US-1920 AC2)", () => {
  const GRUP_HAPUS = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a39";
  const batal = (o: Partial<DetailPesanan> = {}) =>
    detail({
      status: "cancelled",
      location_kind: "onsite",
      onsite_address: "Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat",
      participant_selection: {
        kind: "groups",
        groups: [
          { corporate_participant_group_id: GRUP_A, name: "Keuangan" },
          { corporate_participant_group_id: GRUP_HAPUS, name: "Gudang" },
        ],
      },
      ...o,
    });
  const renderPengganti = (api: KlienPesanan, items: readonly ButirKatalog[] = [butir()]) =>
    render(
      <WizardPesanan csrfToken="c" paketId="" penggantiId={PESANAN} klienKatalog={katalog(items)} klienPesanan={api} klienGrup={klienGrup()} />,
      dalamMain,
    );

  test("isian pesanan Dibatalkan diisikan: layanan terpilih, lokasi on-site dan alamat, grup yang masih ada; grup terhapus diberi tahu", async () => {
    const detailFn = vi.fn(() => ok(batal()));
    const pratinjauFn = vi.fn((i: IsianPratinjau) =>
      ok(pratinjau(i.all_participants === true ? {} : { groups: [{ corporate_participant_group_id: GRUP_A, name: "Keuangan", member_count: 8 }] })),
    );
    const { container } = renderPengganti(pesanan({ detail: detailFn, pratinjau: pratinjauFn }));
    expect(await screen.findByRole("heading", { level: 1, name: "Buat pesanan pengganti" })).toBeTruthy();
    expect(await screen.findByText("Isian dari pesanan yang dibatalkan")).toBeTruthy();
    expect(screen.getByText(/diambil dari pesanan Paket MCU dasar yang dibatalkan/)).toBeTruthy();
    expect(detailFn).toHaveBeenCalledWith(PESANAN);
    expect(screen.getByRole("button", { name: "Layanan terpilih Paket MCU dasar di Klinik Sehat Sentosa" })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    lanjut("Lanjut ke lokasi");
    await judulLangkah("Lokasi pelaksanaan");
    expect(screen.getByLabelText<HTMLInputElement>("Di kantor perusahaan (on-site)", { exact: false }).checked).toBe(true);
    expect(screen.getByLabelText<HTMLInputElement>("Alamat pelaksanaan", { exact: false }).value).toBe("Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat");
    lanjut("Lanjut ke peserta");
    await judulLangkah("Peserta");
    expect(await screen.findByText("Sebagian grup sudah dihapus")).toBeTruthy();
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /Keuangan/ }).checked).toBe(true);
    await waitFor(() => {
      expect(pratinjauFn).toHaveBeenLastCalledWith(expect.objectContaining({ catalog_item_id: PAKET, participant_group_ids: [GRUP_A] }));
    });
    expect(pratinjauFn.mock.calls.some(([i]) => i.participant_group_ids?.includes(GRUP_HAPUS) === true)).toBe(false);
  });

  test("layanan yang tidak tersedia lagi: tetap di langkah layanan tanpa pilihan, lokasi dan peserta diisikan", async () => {
    renderPengganti(pesanan({ detail: () => ok(batal({ participant_selection: { kind: "all_participants", groups: [] } })) }), [
      butir({ catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a40", service_name: "Paket lab" }),
    ]);
    expect(await screen.findByText(/Layanan Paket MCU dasar tidak tersedia lagi untuk perusahaan Anda/)).toBeTruthy();
    expect(screen.getByRole("heading", { level: 2, name: "Pilih layanan" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Layanan terpilih/ })).toBeNull();
    lanjut("Lanjut ke lokasi");
    expect(screen.getByText(PESAN_PILIH_PAKET)).toBeTruthy();
  });

  test("negatif: pesanan asal bukan Dibatalkan, tidak ditemukan, atau milik perusahaan lain = wizard kosong dengan peringatan", async () => {
    for (const asal of [() => ok(detail({ status: "awaiting_payment" })), () => gagal(404, RC.tidakDitemukan, "x")]) {
      const { unmount } = renderPengganti(pesanan({ detail: asal }));
      expect(await screen.findByText(PESAN_PENGGANTI_GAGAL)).toBeTruthy();
      expect(screen.getByRole("heading", { level: 1, name: "Buat pesanan" })).toBeTruthy();
      expect(screen.queryByText("Isian dari pesanan yang dibatalkan")).toBeNull();
      expect(screen.queryByRole("button", { name: /^Layanan terpilih/ })).toBeNull();
      unmount();
    }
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
