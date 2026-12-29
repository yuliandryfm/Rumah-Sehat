import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import {
  buatKlienPendaftaranRekanan,
  galatPendaftaran,
  type DetailPendaftaran,
  type Gagal,
  type Hasil,
  type KlienPendaftaranRekanan,
  type RingkasanPendaftaran,
} from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  dokumenKedaluwarsa,
  formatTanggal,
  hariIniWib,
  identitasBerubah,
  isianDariDetail,
  kembaliKeVerifikasi,
  kolomTerkunci,
  tanpaPerubahan,
  validasiDataRekanan,
  validasiPendaftaran,
  type IsianPendaftaran,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { DaftarPendaftaranRekanan } from "./DaftarPendaftaranRekanan.tsx";
import { DetailPendaftaranRekanan } from "./DetailPendaftaranRekanan.tsx";
import { FormPendaftaranRekanan } from "./FormPendaftaranRekanan.tsx";
import { FormUbahRekanan } from "./FormUbahRekanan.tsx";

const router = { push: vi.fn(), refresh: vi.fn() };
vi.mock("next/navigation", () => ({ usePathname: () => "/pendaftaran-rekanan", useRouter: () => router }));

beforeAll(() => {
  document.documentElement.lang = "id";
});
beforeEach(() => {
  router.push.mockReset();
});
afterEach(cleanup);

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const REKANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c01";
const DOK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c02";
const LAMPAU = "2026-12-01T03:00:00Z";
const VERSI = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SEMUA_FIELD = ["legal_name", "display_name", "partner_type", "address_line", "province_name", "city_name", "postal_code", "time_zone", "system_source"] as const;
const FIELD_AKTIF = ["legal_name", "display_name", "partner_type", "address_line", "province_name", "city_name", "postal_code", "time_zone"] as const;
const FIELD_VERIFIKASI_ULANG = ["legal_name", "partner_type"] as const;

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });
const gagal = (status: number, kode: string | null, isian: Gagal["isian"] = []): Promise<Gagal> =>
  Promise.resolve({ ...galatPendaftaran(status, kode === null ? null : amplopGalat(kode)), isian });

const ringkasan = (o: Partial<RingkasanPendaftaran> = {}): RingkasanPendaftaran => ({
  partner_id: REKANAN,
  legal_name: "PT Klinik Sehat Sentosa",
  display_name: "Klinik Sehat Sentosa",
  partner_type: "clinic",
  also_outlet: true,
  city_name: "Jakarta Selatan",
  province_name: "DKI Jakarta",
  system_source: "own_system",
  lifecycle_status: "pending_verification",
  integration_status: "not_started",
  registered_at: LAMPAU,
  reverification_requested_at: null,
  license_document_count: 1,
  conditions: { documents_approved: false, margin_configured: true, integration_active: false },
  ...o,
});

const detail = (o: Partial<DetailPendaftaran> = {}): DetailPendaftaran => ({
  partner_id: REKANAN,
  legal_name: "PT Klinik Sehat Sentosa",
  display_name: "Klinik Sehat Sentosa",
  partner_type: "clinic",
  capabilities: ["clinic", "outlet"],
  address_line: "Jl. Kesehatan No. 1",
  province_name: "DKI Jakarta",
  city_name: "Jakarta Selatan",
  postal_code: "12345",
  time_zone: "Asia/Jakarta",
  system_source: "own_system",
  lifecycle_status: "pending_verification",
  status_reason: null,
  integration_status: "not_started",
  registered_at: LAMPAU,
  reverification_requested_at: null,
  license_documents: [
    {
      license_document_id: DOK,
      document_type_code: "business_license",
      document_number: "NIB-001",
      issued_on: "2026-01-02",
      expires_on: "2031-01-02",
      review_status: "pending",
      reviewed_at: null,
      rejection_reason: null,
      added_at: LAMPAU,
    },
  ],
  settlement: { active_account_last4: null, has_pending_account: false },
  conditions: { documents_approved: false, margin_configured: true, integration_active: false },
  data_version: VERSI,
  editable_fields: [...SEMUA_FIELD],
  reverification_fields: [],
  ...o,
});

/** Rekanan Aktif dengan dokumen izin Disetujui (KEPUTUSAN-1832). */
const detailAktif = (o: Partial<DetailPendaftaran> = {}): DetailPendaftaran => {
  const d = detail();
  return detail({
    lifecycle_status: "active",
    editable_fields: [...FIELD_AKTIF],
    reverification_fields: [...FIELD_VERIFIKASI_ULANG],
    license_documents: d.license_documents.map((x) => ({ ...x, review_status: "approved" as const, reviewed_at: LAMPAU })),
    conditions: { ...d.conditions, documents_approved: true },
    ...o,
  });
};

function klien(o: Partial<KlienPendaftaranRekanan> = {}): KlienPendaftaranRekanan {
  const tolak = () => gagal(500, null);
  return { daftar: () => ok([]), detail: () => ok(detail()), daftarkan: tolak, ubah: tolak, bukaDokumen: tolak, hapus: tolak, periksaDokumen: tolak, putuskan: tolak, ...o };
}

const isianSah = (o: Partial<IsianPendaftaran> = {}): IsianPendaftaran => ({
  legal_name: "PT Lab Prima",
  display_name: "Lab Prima",
  partner_type: "lab",
  also_outlet: false,
  address_line: "Jl. Lab 2",
  province_name: "Jawa Barat",
  city_name: "Bandung",
  postal_code: "",
  time_zone: "Asia/Jakarta",
  system_source: "rme_minimal",
  dokumen: [{ kunci: "a", berkas: new File(["x"], "izin.pdf", { type: "application/pdf" }), nomor: "", terbit: "", berakhir: "" }],
  ...o,
});

describe("model pendaftaran rekanan", () => {
  test("validasi tampilan: wajib, kode pos angka, zona waktu, dokumen, tanggal berakhir", () => {
    expect(validasiPendaftaran(isianSah())).toEqual({});
    const g = validasiPendaftaran(
      isianSah({
        legal_name: " ",
        partner_type: "",
        postal_code: "12a",
        time_zone: "Europe/London",
        system_source: "",
        dokumen: [{ kunci: "a", berkas: null, nomor: "", terbit: "2027-01-02", berakhir: "2027-01-01" }],
      }),
    );
    expect(Object.keys(g).sort()).toEqual(
      [
        "legal_name",
        "partner_type",
        "postal_code",
        "time_zone",
        "system_source",
        "license_documents[0].upload_slot_id",
        "license_documents[0].expires_on",
      ].sort(),
    );
    expect(validasiPendaftaran(isianSah({ dokumen: [] }))["license_documents"]).toMatch(/minimal satu/);
    expect(formatTanggal("2031-01-02")).toMatch(/2031/);
    expect(formatTanggal(null)).toBe("-");
  });

  test("klien: slot unggah tiap berkas, unggah tanpa cookie, lalu simpan dengan slot; CSRF di header", async () => {
    const panggilan: { url: string; body: unknown }[] = [];
    const fetchBff = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      expect(r.headers.get("x-csrf-token")).toBe("csrf");
      const body: unknown = r.method === "POST" ? await r.json() : null;
      panggilan.push({ url: new URL(r.url).pathname, body });
      if (r.url.endsWith("/partner-license-document-upload-slots")) {
        return Response.json(
          amplop({ upload_slot_id: `slot-${String(panggilan.length)}`, expires_at: LAMPAU, method: "put", url: "https://unggah.contoh/b", fields: [], headers: [] }),
          { status: 201 },
        );
      }
      return Response.json(amplop({ partner_id: REKANAN, lifecycle_status: "pending_verification", registered_at: LAMPAU }), { status: 201 });
    });
    const fetchUnggah = vi.fn(() => Promise.resolve(new Response(null, { status: 200 })));
    const k = buatKlienPendaftaranRekanan("csrf", { basis: "http://bff.uji/bff", fetch: fetchBff, fetchUnggah });
    const berkas = new File(["%PDF"], "izin.pdf", { type: "application/pdf" });
    const h = await k.daftarkan({
      legal_name: "PT A",
      display_name: "A",
      partner_type: "clinic",
      also_outlet: true,
      address_line: "Jl",
      province_name: "P",
      city_name: "K",
      postal_code: null,
      time_zone: "Asia/Jakarta",
      system_source: "own_system",
      dokumen: [
        { berkas, nomor: "N1", terbit: null, berakhir: "2030-01-01" },
        { berkas, nomor: null, terbit: null, berakhir: null },
      ],
    });
    expect(h).toEqual({ ok: true, data: { partner_id: REKANAN } });
    expect(fetchUnggah).toHaveBeenCalledTimes(2);
    expect((fetchUnggah.mock.calls[0] as unknown as [string, RequestInit])[1].credentials).toBe("omit");
    expect(panggilan.map((p) => p.url)).toEqual([
      "/bff/backoffice/v1/partner-license-document-upload-slots",
      "/bff/backoffice/v1/partner-license-document-upload-slots",
      "/bff/backoffice/v1/partner-onboarding",
    ]);
    expect(panggilan[0]?.body).toEqual({ content_type: "application/pdf", size_bytes: 4 });
    expect(panggilan[2]?.body).toEqual({
      legal_name: "PT A",
      display_name: "A",
      partner_type: "clinic",
      also_outlet: true,
      address_line: "Jl",
      province_name: "P",
      city_name: "K",
      time_zone: "Asia/Jakarta",
      system_source: "own_system",
      license_documents: [
        { document_type_code: "business_license", upload_slot_id: "slot-1", document_number: "N1", expires_on: "2030-01-01" },
        { document_type_code: "business_license", upload_slot_id: "slot-2" },
      ],
    });
  });

  test("klien negatif: unggah gagal tidak menyimpan pendaftaran; 409 3005 dan 415 dipetakan ke pesan terkendali", async () => {
    const fetchBff = vi.fn(() =>
      Promise.resolve(Response.json(amplop({ upload_slot_id: "s", expires_at: LAMPAU, method: "post", url: "https://u/b", fields: [{ name: "key", value: "k" }], headers: [] }), { status: 201 })),
    );
    const k = buatKlienPendaftaranRekanan("csrf", { basis: "http://bff.uji/bff", fetch: fetchBff, fetchUnggah: () => Promise.resolve(new Response(null, { status: 403 })) });
    const h = await k.daftarkan({
      legal_name: "PT A",
      display_name: "A",
      partner_type: "lab",
      also_outlet: false,
      address_line: "Jl",
      province_name: "P",
      city_name: "K",
      postal_code: null,
      time_zone: "Asia/Jakarta",
      system_source: "own_system",
      dokumen: [{ berkas: new File(["x"], "a.png", { type: "image/png" }), nomor: null, terbit: null, berakhir: null }],
    });
    expect(h.ok).toBe(false);
    expect(fetchBff).toHaveBeenCalledTimes(1);
    expect(galatPendaftaran(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/sudah berubah/);
    expect(galatPendaftaran(415, amplopGalat("1001")).pesan).toMatch(/PDF, JPG, atau PNG/);
    const isian = galatPendaftaran(422, amplopGalat("1001", [{ field: "legal_name", message: "Wajib diisi" }]));
    expect(isian.isian).toMatchObject([{ field: "legal_name", message: "Wajib diisi" }]);
  });

  test("klien: pemeriksaan dokumen dan verifikasi mengirim token versi (TD-760)", async () => {
    const badan: unknown[] = [];
    const f = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      badan.push(await r.json());
      return Response.json(amplop({}), { status: 200 });
    });
    const k = buatKlienPendaftaranRekanan("t", { basis: "http://bff.test/bff", fetch: f });
    await k.periksaDokumen(DOK, "reject", "Buram", VERSI);
    await k.putuskan(REKANAN, "approve", null, VERSI);
    expect(badan).toEqual([
      { decision: "reject", rejection_reason: "Buram", data_version: VERSI },
      { decision: "approve", data_version: VERSI },
    ]);
  });

  test("model: kolom terkunci dari editable_fields; identitas berubah hanya untuk nama badan dan jenis", () => {
    expect([...kolomTerkunci([...SEMUA_FIELD])]).toEqual([]);
    expect([...kolomTerkunci([...FIELD_AKTIF])]).toEqual(["system_source"]);
    expect([...kolomTerkunci([])]).toEqual(["legal_name", "partner_type", "system_source"]);
    const a = isianDariDetail(detail());
    expect(identitasBerubah(a, { ...a, legal_name: " PT Klinik Sehat Sentosa " })).toBe(false);
    expect(identitasBerubah(a, { ...a, display_name: "Lain", also_outlet: false, time_zone: "Asia/Makassar" })).toBe(false);
    expect(identitasBerubah(a, { ...a, legal_name: "PT Lain" })).toBe(true);
    expect(identitasBerubah(a, { ...a, partner_type: "lab" })).toBe(true);
  });

  // trace: TD-764 / KEPUTUSAN-1832 (kembali ke verifikasi: nama badan atau jenis termasuk sekaligus outlet, hanya bila
  // server menyatakannya lewat reverification_fields)
  test("model: kembali ke verifikasi hanya untuk nama badan dan jenis (termasuk sekaligus outlet) dari reverification_fields", () => {
    const a = isianDariDetail(detail());
    const k = [...FIELD_VERIFIKASI_ULANG];
    expect(kembaliKeVerifikasi(k, a, { ...a })).toBe(false);
    expect(kembaliKeVerifikasi(k, a, { ...a, legal_name: " PT Klinik Sehat Sentosa " })).toBe(false);
    expect(kembaliKeVerifikasi(k, a, { ...a, display_name: "Lain", address_line: "Jl. Lain", time_zone: "Asia/Makassar" })).toBe(false);
    expect(kembaliKeVerifikasi(k, a, { ...a, legal_name: "PT Lain" })).toBe(true);
    expect(kembaliKeVerifikasi(k, a, { ...a, partner_type: "lab", also_outlet: false })).toBe(true);
    expect(kembaliKeVerifikasi(k, a, { ...a, also_outlet: false })).toBe(true);
    // Status selain Aktif: server mengirim daftar kosong, layar tidak pernah meminta konfirmasi.
    expect(kembaliKeVerifikasi([], a, { ...a, legal_name: "PT Lain", partner_type: "lab" })).toBe(false);
    expect(kembaliKeVerifikasi(["legal_name"], a, { ...a, partner_type: "lab" })).toBe(false);
  });

  test("klien: daftar dan buka dokumen lewat BFF", async () => {
    const f = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      if (r.url.endsWith("/document-download-url")) return Promise.resolve(Response.json(amplop({ url: "https://unduh.contoh/x", expires_at: LAMPAU }), { status: 200 }));
      return Promise.resolve(Response.json(amplopDaftar([ringkasan()]), { status: 200 }));
    });
    const k = buatKlienPendaftaranRekanan("t", { basis: "http://bff.test/bff", fetch: f });
    const d = await k.daftar();
    expect(d.ok && d.data.length).toBe(1);
    expect(await k.bukaDokumen(DOK)).toEqual({ ok: true, data: { url: "https://unduh.contoh/x" } });
  });
});

describe("DaftarPendaftaranRekanan", () => {
  test("status, syarat tampil bertulisan, filter status dan pencarian; tanpa pelanggaran a11y", async () => {
    const item = [
      ringkasan(),
      ringkasan({
        partner_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c09",
        display_name: "Lab Prima",
        legal_name: "PT Lab Prima",
        partner_type: "lab",
        also_outlet: false,
        city_name: "Bandung",
        lifecycle_status: "active",
        integration_status: "active",
        conditions: { documents_approved: true, margin_configured: true, integration_active: true },
      }),
    ];
    const { container } = render(<DaftarPendaftaranRekanan csrfToken="t" klien={klien({ daftar: () => ok(item) })} />);
    const tabel = await screen.findByRole("table");
    expect(within(tabel).getByText("Klinik Sehat Sentosa")).toBeTruthy();
    expect(within(tabel).getByText("Menunggu verifikasi")).toBeTruthy();
    expect(within(tabel).getByText(/Klinik \+ outlet/)).toBeTruthy();
    const syarat = within(tabel).getAllByRole("list", { name: "Syarat tampil untuk pasien" });
    expect(syarat[0]?.textContent).toContain("Dokumen disetujui: belum");
    expect(syarat[0]?.textContent).toContain("Margin diatur: terpenuhi");
    expect(screen.getByRole("link", { name: /Daftarkan rekanan/ }).getAttribute("href")).toBe("/pendaftaran-rekanan/baru");
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "active" } });
    expect(within(screen.getByRole("table")).queryByText("Klinik Sehat Sentosa")).toBeNull();
    fireEvent.change(screen.getByLabelText("Cari nama rekanan atau kota"), { target: { value: "sentosa" } });
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.getByText(/Tidak ada rekanan yang cocok/)).toBeTruthy();
  });

  test("403: pesan terkendali tanpa data", async () => {
    render(<DaftarPendaftaranRekanan csrfToken="t" klien={klien({ daftar: () => gagal(403, "2003") })} />);
    expect(await screen.findByText("Menu ini hanya untuk Verifikator.")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("FormPendaftaranRekanan", () => {
  test("isian kosong: galat per isian tanpa memanggil API; tanpa pelanggaran a11y", async () => {
    const daftarkan = vi.fn(() => gagal(500, null));
    const { container } = render(<FormPendaftaranRekanan csrfToken="t" klien={klien({ daftarkan })} />);
    fireEvent.click(screen.getByRole("button", { name: "Simpan pendaftaran" }));
    expect(await screen.findByText("Nama badan usaha wajib diisi")).toBeTruthy();
    expect(screen.getByText("Pilih jenis rekanan")).toBeTruthy();
    expect(screen.getByText("Pilih berkas dokumen")).toBeTruthy();
    expect(daftarkan).not.toHaveBeenCalled();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(screen.getByLabelText("Berkas dokumen"), { target: { files: [new File(["x"], "a.png", { type: "image/png" })] } });
    expect(screen.queryByText("Pilih berkas dokumen")).toBeNull();
    expect(screen.getByText("Nama badan usaha wajib diisi")).toBeTruthy();
  });

  test("klinik sekaligus outlet: kirim isian lengkap lalu ke detail; rekening tidak diisi di sini", async () => {
    const daftarkan = vi.fn<KlienPendaftaranRekanan["daftarkan"]>(() => ok({ partner_id: REKANAN }));
    render(<FormPendaftaranRekanan csrfToken="t" klien={klien({ daftarkan })} />);
    const isi = (label: string, v: string) => { fireEvent.change(screen.getByLabelText(label), { target: { value: v } }); };
    isi("Nama badan usaha", "PT Klinik Sehat Sentosa");
    isi("Nama tampil", "Klinik Sehat Sentosa");
    fireEvent.click(screen.getByRole("radio", { name: "Klinik" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /sekaligus outlet/ }));
    isi("Alamat usaha", "Jl. Kesehatan No. 1");
    isi("Provinsi", "DKI Jakarta");
    isi("Kota/kabupaten", "Jakarta Selatan");
    fireEvent.click(screen.getByRole("radio", { name: "WITA" }));
    fireEvent.click(screen.getByRole("radio", { name: "Sistem sendiri" }));
    const berkas = new File(["%PDF"], "izin.pdf", { type: "application/pdf" });
    fireEvent.change(screen.getByLabelText("Berkas dokumen"), { target: { files: [berkas] } });
    isi("Nomor dokumen (opsional)", "NIB-001");
    expect(screen.getByText(/Diisi Keuangan setelah rekanan terdaftar/)).toBeTruthy();
    expect(screen.queryByLabelText(/Nomor rekening/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Simpan pendaftaran" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?baru=1`); });
    expect(daftarkan.mock.calls[0]?.[0]).toMatchObject({
      partner_type: "clinic",
      also_outlet: true,
      time_zone: "Asia/Makassar",
      system_source: "own_system",
      postal_code: null,
      dokumen: [{ berkas, nomor: "NIB-001", terbit: null, berakhir: null }],
    });
  });

  test("galat server 422 ditampilkan di isiannya; 415 ditampilkan sebagai pesan berkas", async () => {
    let n = 0;
    const daftarkan = vi.fn(() => {
      n += 1;
      return n === 1 ? gagal(422, "1001", [{ field: "license_documents[0].expires_on", message: "Tanggal berakhir tidak sah" }]) : gagal(415, "1001");
    });
    render(<FormPendaftaranRekanan csrfToken="t" klien={klien({ daftarkan })} />);
    const isi = (label: string, v: string) => { fireEvent.change(screen.getByLabelText(label), { target: { value: v } }); };
    isi("Nama badan usaha", "PT Lab");
    isi("Nama tampil", "Lab");
    fireEvent.click(screen.getByRole("radio", { name: "Laboratorium" }));
    expect(screen.queryByRole("checkbox", { name: /sekaligus outlet/ })).toBeNull();
    isi("Alamat usaha", "Jl");
    isi("Provinsi", "P");
    isi("Kota/kabupaten", "K");
    fireEvent.click(screen.getByRole("radio", { name: "WIB" }));
    fireEvent.click(screen.getByRole("radio", { name: "RME minimalis" }));
    fireEvent.change(screen.getByLabelText("Berkas dokumen"), { target: { files: [new File(["x"], "a.png", { type: "image/png" })] } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan pendaftaran" }));
    expect(await screen.findByText("Tanggal berakhir tidak sah")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan pendaftaran" }));
    expect(await screen.findByText(/PDF berisi skrip/)).toBeTruthy();
  });
});

describe("DetailPendaftaranRekanan", () => {
  test("data, syarat lengkap, dokumen dibuka lewat URL bertanda tangan, rekening hanya ringkasan; tanpa pelanggaran a11y", async () => {
    const buka = vi.spyOn(window, "open").mockReturnValue(null);
    const bukaDokumen = vi.fn(() => ok({ url: "https://unduh.contoh/x" }));
    const { container } = render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} baru klien={klien({ bukaDokumen })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Klinik Sehat Sentosa" })).toBeTruthy();
    expect(screen.getByText("Rekanan terdaftar")).toBeTruthy();
    expect(screen.getByText("Klinik, Outlet")).toBeTruthy();
    expect(screen.getByText("WIB (Asia/Jakarta)")).toBeTruthy();
    expect(screen.getByText(/Belum ada rekening/)).toBeTruthy();
    expect(screen.getByText("Menunggu pemeriksaan")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Buka dokumen izin usaha 1/ }));
    await waitFor(() => { expect(buka).toHaveBeenCalledWith("https://unduh.contoh/x", "_blank", "noopener,noreferrer"); });
    expect(bukaDokumen).toHaveBeenCalledWith(DOK);
    expect(await pelanggaranA11y(container)).toEqual([]);
    buka.mockRestore();
  });

  test("hapus: alasan wajib, lalu soft delete dan kembali ke daftar", async () => {
    const hapus = vi.fn<KlienPendaftaranRekanan["hapus"]>(() => ok({}));
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ hapus })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Hapus pendaftaran" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus pendaftaran" }));
    expect(await within(dialog).findByText("Tulis alasan penghapusan.")).toBeTruthy();
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan penghapusan"), { target: { value: "Terdaftar ganda" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus pendaftaran" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith("/pendaftaran-rekanan"); });
    expect(hapus).toHaveBeenCalledWith(REKANAN, "Terdaftar ganda");
  });

  test("rekanan Aktif: tanpa tombol hapus; rekening aktif tampil 4 digit; 409 dari server tampil terkendali", async () => {
    render(
      <DetailPendaftaranRekanan
        csrfToken="t"
        partnerId={REKANAN}
        klien={klien({ detail: () => ok(detail({ lifecycle_status: "active", settlement: { active_account_last4: "4567", has_pending_account: false } })) })}
      />,
    );
    expect(await screen.findByText("Rekening aktif •••• 4567")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Hapus pendaftaran" })).toBeNull();
  });

  test("409 saat hapus (status berubah) ditampilkan di dialog", async () => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ hapus: () => gagal(409, RC.konflikStatus) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Hapus pendaftaran" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan penghapusan"), { target: { value: "Salah" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus pendaftaran" }));
    expect(await within(dialog).findByText(/sudah berubah/)).toBeTruthy();
    expect(router.push).not.toHaveBeenCalled();
  });

  test("404: pesan tidak ditemukan tanpa data", async () => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => gagal(404, "3001") })} />);
    expect(await screen.findByText(/tidak ditemukan/)).toBeTruthy();
    expect(screen.queryByText("PT Klinik Sehat Sentosa")).toBeNull();
  });
});

describe("DetailPendaftaranRekanan: pemeriksaan dan verifikasi (US-205 AC2)", () => {
  type Dokumen = DetailPendaftaran["license_documents"][number];
  const dasar: Dokumen = {
    license_document_id: DOK,
    document_type_code: "business_license",
    document_number: "NIB-001",
    issued_on: "2026-01-02",
    expires_on: "2031-01-02",
    review_status: "pending",
    reviewed_at: null,
    rejection_reason: null,
    added_at: LAMPAU,
  };
  const dokumen = (o: Partial<Dokumen> = {}): Dokumen => ({ ...dasar, ...o });

  test("setujui dokumen memuat ulang detail; verifikasi terkunci sampai semua dokumen disetujui; tanpa pelanggaran a11y", async () => {
    const periksaDokumen = vi.fn<KlienPendaftaranRekanan["periksaDokumen"]>(() => ok({}));
    const muat = vi.fn<KlienPendaftaranRekanan["detail"]>(() => ok(detail()));
    const { container } = render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: muat, periksaDokumen })} />);
    const verif = await screen.findByRole("button", { name: "Verifikasi rekanan" });
    expect((verif as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("0 dari 1 dokumen disetujui.")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Setujui dokumen izin usaha 1" }));
    await waitFor(() => { expect(periksaDokumen).toHaveBeenCalledWith(DOK, "approve", null, VERSI); });
    await waitFor(() => { expect(muat).toHaveBeenCalledTimes(2); });
  });

  test("tolak dokumen: alasan wajib di layar, lalu dikirim dengan alasan", async () => {
    const periksaDokumen = vi.fn<KlienPendaftaranRekanan["periksaDokumen"]>(() => ok({}));
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ periksaDokumen })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tolak dokumen izin usaha 1" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Tolak dokumen izin usaha 1?")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak dokumen" }));
    expect(await within(dialog).findByText("Tulis alasan penolakan.")).toBeTruthy();
    expect(periksaDokumen).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan penolakan"), { target: { value: " Tidak terbaca " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak dokumen" }));
    await waitFor(() => { expect(periksaDokumen).toHaveBeenCalledWith(DOK, "reject", "Tidak terbaca", VERSI); });
    await waitFor(() => { expect(screen.queryByRole("alertdialog")).toBeNull(); });
  });

  test("semua dokumen disetujui: konfirmasi lalu verifikasi", async () => {
    const putuskan = vi.fn<KlienPendaftaranRekanan["putuskan"]>(() => ok({}));
    const d = detail({ license_documents: [dokumen({ review_status: "approved", reviewed_at: LAMPAU })] });
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(d), putuskan })} />);
    expect(await screen.findByText(/Rekanan siap diverifikasi/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui dokumen izin usaha 1" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Verifikasi rekanan" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Verifikasi rekanan" }));
    await waitFor(() => { expect(putuskan).toHaveBeenCalledWith(REKANAN, "approve", null, VERSI); });
  });

  test("422 dari server saat verifikasi tampil di dialog", async () => {
    const d = detail({ license_documents: [dokumen({ review_status: "approved" })] });
    const putuskan = () => gagal(422, "1001", [{ field: "license_documents", message: "Setujui semua dokumen izin sebelum memverifikasi rekanan" }]);
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(d), putuskan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Verifikasi rekanan" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Verifikasi rekanan" }));
    expect(await within(dialog).findByText("Setujui semua dokumen izin sebelum memverifikasi rekanan")).toBeTruthy();
  });

  test("tolak pendaftaran dengan alasan; galat isian server tampil di bawah isian", async () => {
    const putuskan = vi
      .fn<KlienPendaftaranRekanan["putuskan"]>()
      .mockImplementationOnce(() => gagal(422, "1001", [{ field: "reason", message: "Alasan paling banyak 500 karakter tanpa karakter kontrol" }]))
      .mockImplementationOnce(() => ok({}));
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ putuskan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tolak pendaftaran" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan penolakan"), { target: { value: "Izin tidak sesuai" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pendaftaran" }));
    expect(await within(dialog).findByText(/paling banyak 500 karakter/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pendaftaran" }));
    await waitFor(() => { expect(putuskan).toHaveBeenLastCalledWith(REKANAN, "reject", "Izin tidak sesuai", VERSI); });
  });

  test("dokumen kedaluwarsa: tanpa tombol setujui, dengan keterangan; dokumen ditolak menampilkan alasannya", async () => {
    const d = detail({
      license_documents: [
        dokumen({ expires_on: "2020-01-02", issued_on: "2019-01-02" }),
        dokumen({ license_document_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f2c03", review_status: "rejected", rejection_reason: "Buram" }),
      ],
    });
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByText(/tidak dapat disetujui/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui dokumen izin usaha 1" })).toBeNull();
    expect(screen.getByRole("button", { name: "Tolak dokumen izin usaha 1" })).toBeTruthy();
    expect(screen.getByText("Alasan penolakan: Buram")).toBeTruthy();
    expect(screen.getByText(/Ada dokumen yang ditolak/)).toBeTruthy();
  });

  test("rekanan Ditolak: alasan tampil, tanpa keputusan, pendaftaran dapat dihapus", async () => {
    const d = detail({ lifecycle_status: "rejected", status_reason: "Izin usaha tidak berlaku" });
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByText("Alasan: Izin usaha tidak berlaku")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Verifikasi rekanan" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak dokumen izin usaha 1" })).toBeNull();
    expect(screen.getByRole("button", { name: "Hapus pendaftaran" })).toBeTruthy();
  });

  // trace: TD-760 negatif (keputusan dengan data rekanan yang sudah berubah: 3504, dijelaskan dan dimuat ulang)
  test("3504 saat setujui dokumen, tolak, atau verifikasi: pesan muat ulang dan detail dimuat ulang", async () => {
    const muat = vi.fn<KlienPendaftaranRekanan["detail"]>(() => ok(detail({ license_documents: [dokumen({ review_status: "approved" })] })));
    const putuskan = vi.fn<KlienPendaftaranRekanan["putuskan"]>(() => gagal(409, RC.dataRekananBerubah));
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: muat, putuskan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Verifikasi rekanan" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Verifikasi rekanan" }));
    expect(await within(dialog).findByText(/Data rekanan baru saja diubah/)).toBeTruthy();
    await waitFor(() => { expect(muat).toHaveBeenCalledTimes(2); });
    cleanup();

    const muat2 = vi.fn<KlienPendaftaranRekanan["detail"]>(() => ok(detail()));
    const periksaDokumen = vi.fn<KlienPendaftaranRekanan["periksaDokumen"]>(() => gagal(409, RC.dataRekananBerubah));
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: muat2, periksaDokumen })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Setujui dokumen izin usaha 1" }));
    expect(await screen.findByText(/Data rekanan baru saja diubah/)).toBeTruthy();
    expect(screen.getByText("Pemeriksaan tidak tersimpan")).toBeTruthy();
    await waitFor(() => { expect(muat2).toHaveBeenCalledTimes(2); });
    fireEvent.click(screen.getByRole("button", { name: "Tolak dokumen izin usaha 1" }));
    const tolak = screen.getByRole("alertdialog");
    fireEvent.change(within(tolak).getByLabelText("Alasan penolakan"), { target: { value: "Buram" } });
    fireEvent.click(within(tolak).getByRole("button", { name: "Tolak dokumen" }));
    expect(await within(tolak).findByText(/Data rekanan baru saja diubah/)).toBeTruthy();
    await waitFor(() => { expect(muat2).toHaveBeenCalledTimes(3); });
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });

  test("model: dokumen kedaluwarsa dinilai per tanggal WIB", () => {
    expect(hariIniWib(new Date("2026-12-13T17:30:00Z"))).toBe("2026-12-14");
    expect(dokumenKedaluwarsa("2026-12-13", "2026-12-14")).toBe(true);
    expect(dokumenKedaluwarsa("2026-12-14", "2026-12-14")).toBe(false);
    expect(dokumenKedaluwarsa(null, "2026-12-14")).toBe(false);
  });
});

// trace: TD-656 (ubah data pendaftaran rekanan Menunggu verifikasi oleh Verifikator)
describe("model ubah data rekanan (TD-656)", () => {
  test("isian dari detail, validasi tanpa dokumen, dan pembanding perubahan setelah dipangkas", () => {
    const a = isianDariDetail(detail());
    expect(a).toEqual({
      legal_name: "PT Klinik Sehat Sentosa",
      display_name: "Klinik Sehat Sentosa",
      partner_type: "clinic",
      also_outlet: true,
      address_line: "Jl. Kesehatan No. 1",
      province_name: "DKI Jakarta",
      city_name: "Jakarta Selatan",
      postal_code: "12345",
      time_zone: "Asia/Jakarta",
      system_source: "own_system",
    });
    expect(isianDariDetail(detail({ postal_code: null, partner_type: "lab", capabilities: ["lab"] }))).toMatchObject({ postal_code: "", also_outlet: false });
    expect(validasiDataRekanan(a)).toEqual({});
    expect(Object.keys(validasiDataRekanan({ ...a, city_name: " ", time_zone: "Europe/London" })).sort()).toEqual(["city_name", "time_zone"]);
    expect(tanpaPerubahan(a, { ...a, display_name: " Klinik Sehat Sentosa " })).toBe(true);
    expect(tanpaPerubahan(a, { ...a, display_name: "Klinik Sehat Sentosa Baru" })).toBe(false);
    // Outlet hanya berarti untuk klinik: lab dengan centang tersisa dianggap sama dengan lab tanpa centang.
    const lab = { ...a, partner_type: "lab" as const, also_outlet: false };
    expect(tanpaPerubahan(lab, { ...lab, also_outlet: true })).toBe(true);
  });

  test("klien: PUT ke BFF dengan data utuh, token versi, dan CSRF; 409 3504 dipetakan ke pesan muat ulang", async () => {
    const dikirim: { method: string; url: string; csrf: string | null; body: unknown }[] = [];
    let jawab: Response = Response.json(amplop(detail({ display_name: "Klinik Baru" })), { status: 200 });
    const f = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      dikirim.push({ method: r.method, url: r.url, csrf: r.headers.get("x-csrf-token"), body: await r.json() });
      return jawab;
    });
    const k = buatKlienPendaftaranRekanan("csrf-ubah", { basis: "http://bff.uji/bff", fetch: f });
    const isi = {
      legal_name: "PT Klinik Sehat Sentosa",
      display_name: "Klinik Baru",
      partner_type: "clinic" as const,
      also_outlet: false,
      address_line: "Jl. Kesehatan No. 1",
      province_name: "DKI Jakarta",
      city_name: "Jakarta Selatan",
      postal_code: null,
      time_zone: "Asia/Makassar",
      system_source: "rme_minimal" as const,
      data_version: VERSI,
    };
    const h = await k.ubah(REKANAN, isi);
    expect(h.ok && h.data.display_name).toBe("Klinik Baru");
    expect(dikirim[0]?.method).toBe("PUT");
    expect(dikirim[0]?.url).toBe(`http://bff.uji/bff/backoffice/v1/partner-onboarding/${REKANAN}`);
    expect(dikirim[0]?.csrf).toBe("csrf-ubah");
    expect(dikirim[0]?.body).toEqual(Object.fromEntries(Object.entries(isi).filter(([k]) => k !== "postal_code")));
    jawab = Response.json(amplopGalat(RC.dataRekananBerubah), { status: 409 });
    const g = await k.ubah(REKANAN, isi);
    expect(g.ok).toBe(false);
    expect(!g.ok && g.kode).toBe("3504");
    expect(!g.ok && g.pesan).toMatch(/sudah diubah Verifikator lain/);
  });
});

describe("FormUbahRekanan (TD-656)", () => {
  test("isian terisi dari detail; ubah nama tampil dan zona waktu lalu simpan dengan token versi; tanpa pelanggaran a11y", async () => {
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(detail()));
    const { container } = render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ ubah })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Ubah data rekanan" })).toBeTruthy();
    const nama = screen.getByLabelText<HTMLInputElement>(/^Nama tampil/);
    expect(nama.value).toBe("Klinik Sehat Sentosa");
    expect(screen.getByRole("checkbox", { name: /sekaligus outlet/ })).toHaveProperty("checked", true);
    expect(screen.queryByText(/Dokumen izin usaha/i, { selector: "h2" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.change(nama, { target: { value: "  Klinik Sentosa Utama " } });
    fireEvent.click(screen.getByRole("radio", { name: /WITA/ }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?diubah=1`); });
    expect(ubah).toHaveBeenCalledWith(REKANAN, {
      legal_name: "PT Klinik Sehat Sentosa",
      display_name: "Klinik Sentosa Utama",
      partner_type: "clinic",
      also_outlet: true,
      address_line: "Jl. Kesehatan No. 1",
      province_name: "DKI Jakarta",
      city_name: "Jakarta Selatan",
      postal_code: "12345",
      time_zone: "Asia/Makassar",
      system_source: "own_system",
      data_version: VERSI,
    });
  });

  test("negatif: tanpa perubahan tidak memanggil API; isian kosong ditandai sebelum kirim", async () => {
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(detail()));
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ ubah })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Belum ada perubahan")).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/^Kota\/kabupaten/), { target: { value: " " } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Kota/kabupaten wajib diisi")).toBeTruthy();
    expect(ubah).not.toHaveBeenCalled();
    expect(router.push).not.toHaveBeenCalled();
  });

  test("negatif: 3504 menawarkan muat data terbaru dan mengisi ulang formulir; 422 server tampil di isiannya", async () => {
    let versiKe = 0;
    const muat = vi.fn(() => {
      versiKe += 1;
      return ok(detail(versiKe === 1 ? {} : { display_name: "Klinik Diubah Rekan", data_version: VERSI.replace("0", "f") }));
    });
    const ubah = vi
      .fn<KlienPendaftaranRekanan["ubah"]>()
      .mockImplementationOnce(() => gagal(409, RC.dataRekananBerubah))
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid, [{ field: "display_name", message: "Nama tampil harus 1 sampai 200 karakter tanpa karakter kontrol" }]));
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: muat, ubah })} />);
    fireEvent.change(await screen.findByLabelText(/^Nama tampil/), { target: { value: "Klinik Versi Saya" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Data rekanan sudah berubah")).toBeTruthy();
    expect(router.push).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Muat data terbaru" }));
    await waitFor(() => { expect(screen.getByLabelText<HTMLInputElement>(/^Nama tampil/).value).toBe("Klinik Diubah Rekan"); });
    expect(screen.queryByText("Data rekanan sudah berubah")).toBeNull();
    expect(muat).toHaveBeenCalledTimes(2);
    fireEvent.change(screen.getByLabelText(/^Nama tampil/), { target: { value: "Klinik Lagi" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Nama tampil harus 1 sampai 200 karakter tanpa karakter kontrol")).toBeTruthy();
    expect(ubah.mock.calls[1]?.[1].data_version).toBe(VERSI.replace("0", "f"));
  });

  test("rekanan Nonaktif (tanpa field yang dapat diubah): tanpa formulir, penjelasan dan tautan kembali", async () => {
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(detail({ lifecycle_status: "inactive", editable_fields: [] })) })} />);
    expect(await screen.findByText("Data rekanan tidak dapat diubah")).toBeTruthy();
    expect(screen.queryByRole("form", { name: "Formulir ubah data rekanan" })).toBeNull();
    expect(screen.getByRole("link", { name: "Kembali ke detail rekanan" }).getAttribute("href")).toBe(`/pendaftaran-rekanan/${REKANAN}`);
  });

  // trace: KEPUTUSAN-1824 (dokumen Disetujui kembali Menunggu pemeriksaan bila nama badan atau jenis berubah)
  test("dokumen sudah disetujui: penjelasan, lalu peringatan saat nama badan berubah; simpan menandai periksa ulang", async () => {
    const d = detail();
    const disetujui = detail({ license_documents: d.license_documents.map((x) => ({ ...x, review_status: "approved" as const })) });
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(disetujui));
    const { container } = render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(disetujui), ubah })} />);
    expect(await screen.findByText("1 dokumen izin sudah disetujui")).toBeTruthy();
    expect(screen.getByText(/kembali ke Menunggu pemeriksaan untuk dicocokkan ulang/)).toBeTruthy();
    // Nama tampil saja: tidak memengaruhi dokumen.
    fireEvent.change(screen.getByLabelText(/^Nama tampil/), { target: { value: "Klinik Sentosa Baru" } });
    expect(screen.queryByText("1 dokumen izin akan kembali ke Menunggu pemeriksaan")).toBeNull();
    fireEvent.change(screen.getByLabelText(/^Nama badan usaha/), { target: { value: "PT Klinik Sentosa Baru" } });
    expect(await screen.findByText("1 dokumen izin akan kembali ke Menunggu pemeriksaan")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?diubah=1&periksa_ulang=1`); });
    // Jenis kembali sama dan nama badan dikembalikan: peringatan hilang.
    fireEvent.change(screen.getByLabelText(/^Nama badan usaha/), { target: { value: "PT Klinik Sehat Sentosa " } });
    expect(screen.queryByText("1 dokumen izin akan kembali ke Menunggu pemeriksaan")).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: /^Laboratorium/ }));
    expect(await screen.findByText("1 dokumen izin akan kembali ke Menunggu pemeriksaan")).toBeTruthy();
  });

  // trace: KEPUTUSAN-1823, KEPUTUSAN-1832 (rekanan Aktif: nama tampil, alamat, dan zona waktu langsung; nama badan dan
  // jenis dengan verifikasi ulang; sumber sistem terkunci)
  test("rekanan Aktif: sumber sistem terkunci; nama badan dan jenis dapat diubah dengan penjelasan; zona waktu berubah dijelaskan; kirim data utuh tanpa konfirmasi; tanpa pelanggaran a11y", async () => {
    const aktif = detailAktif();
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(aktif));
    const { container } = render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(aktif), ubah })} />);
    expect(await screen.findByText("Nama badan usaha dan jenis rekanan memerlukan verifikasi ulang")).toBeTruthy();
    expect(screen.getByRole("textbox", { name: /^Nama badan usaha/ })).toBeTruthy();
    expect(screen.getByRole("radio", { name: /^Laboratorium/ })).toBeTruthy();
    expect(screen.getByRole("checkbox", { name: /sekaligus outlet/ })).toBeTruthy();
    expect(screen.queryByRole("radio", { name: /^Sistem sendiri/ })).toBeNull();
    const sumber = screen.getByRole("group", { name: "Data layanan rekanan berasal dari" });
    expect(within(sumber).getByText("Sistem sendiri")).toBeTruthy();
    expect(within(sumber).getByText("Terkunci")).toBeTruthy();
    expect(screen.queryByText("Rekanan akan kembali ke Menunggu verifikasi")).toBeNull();
    expect(screen.queryByText("Zona waktu berubah")).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: /WIT\b/ }));
    expect(await screen.findByText("Zona waktu berubah")).toBeTruthy();
    expect(screen.getByText(/tetap memakai zona waktu saat dijadwalkan/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/^Alamat usaha/), { target: { value: " Jl. Pindah No. 2 " } });
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?diubah=1`); });
    expect(ubah).toHaveBeenCalledWith(REKANAN, {
      legal_name: "PT Klinik Sehat Sentosa",
      display_name: "Klinik Sehat Sentosa",
      partner_type: "clinic",
      also_outlet: true,
      address_line: "Jl. Pindah No. 2",
      province_name: "DKI Jakarta",
      city_name: "Jakarta Selatan",
      postal_code: "12345",
      time_zone: "Asia/Jayapura",
      system_source: "own_system",
      data_version: VERSI,
    });
  });

  test("rekanan Aktif negatif: galat not_allowed dari server tampil di nilai terkunci", async () => {
    const aktif = detailAktif();
    const ubah = () => gagal(422, RC.dataTidakValid, [{ field: "system_source", message: "Sumber sistem tidak dapat diubah setelah rekanan pernah Aktif" }]);
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(aktif), ubah })} />);
    fireEvent.change(await screen.findByLabelText(/^Nama tampil/), { target: { value: "Klinik Baru" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    const sumber = screen.getByRole("group", { name: "Data layanan rekanan berasal dari" });
    expect(await within(sumber).findByText("Sumber sistem tidak dapat diubah setelah rekanan pernah Aktif")).toBeTruthy();
    expect(screen.getByText("Perubahan belum tersimpan")).toBeTruthy();
    expect(router.push).not.toHaveBeenCalled();
  });

  // trace: TD-764 / KEPUTUSAN-1832 (nama badan rekanan Aktif diubah: peringatan akibat, dialog konfirmasi, kirim
  // confirm_reverification; batal tidak mengirim)
  test("rekanan Aktif: nama badan berubah = peringatan kembali ke verifikasi, dapat dikembalikan, lalu dialog konfirmasi sebelum kirim; tanpa pelanggaran a11y", async () => {
    const aktif = detailAktif();
    const hasil = detail({ legal_name: "PT Klinik Sentosa Baru", reverification_requested_at: LAMPAU, editable_fields: [...FIELD_AKTIF] });
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(hasil));
    const { container } = render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(aktif), ubah })} />);
    const badan = await screen.findByRole("textbox", { name: /^Nama badan usaha/ });
    fireEvent.change(badan, { target: { value: "PT Klinik Sentosa Baru" } });
    expect(await screen.findByText("Rekanan akan kembali ke Menunggu verifikasi")).toBeTruthy();
    expect(screen.getByText(/1 dokumen izin yang sudah disetujui kembali ke Menunggu pemeriksaan/)).toBeTruthy();
    expect(screen.getByText(/tidak tampil untuk pesanan baru pasien dan perusahaan/)).toBeTruthy();
    expect(screen.getByText(/Pesanan dan jadwal yang sudah ada tetap berjalan/)).toBeTruthy();
    // Dikembalikan: peringatan hilang.
    fireEvent.click(screen.getByRole("button", { name: "Kembalikan nama badan dan jenis" }));
    expect(screen.getByRole<HTMLInputElement>("textbox", { name: /^Nama badan usaha/ }).value).toBe("PT Klinik Sehat Sentosa");
    expect(screen.queryByText("Rekanan akan kembali ke Menunggu verifikasi")).toBeNull();
    fireEvent.change(screen.getByRole("textbox", { name: /^Nama badan usaha/ }), { target: { value: "PT Klinik Sentosa Baru" } });

    // Simpan membuka dialog; Batal tidak mengirim apa pun.
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Kembalikan rekanan ke verifikasi?" });
    expect(within(dialog).getByText(/1 dokumen izin yang sudah disetujui/)).toBeTruthy();
    expect(await pelanggaranA11y(container.ownerDocument.body)).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(ubah).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    dialog = await screen.findByRole("alertdialog", { name: "Kembalikan rekanan ke verifikasi?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan dan verifikasi ulang" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?diubah=1&periksa_ulang=1&verifikasi_ulang=1`); });
    expect(ubah).toHaveBeenCalledTimes(1);
    expect(ubah.mock.calls[0]?.[1]).toMatchObject({ legal_name: "PT Klinik Sentosa Baru", partner_type: "clinic", also_outlet: true, konfirmasiVerifikasiUlang: true });
  });

  // trace: TD-764 / KEPUTUSAN-1832, KEPUTUSAN-1824 negatif (sekaligus outlet saja: dokumen tetap disetujui; galat server
  // setelah konfirmasi menutup dialog dan tampil di formulir)
  test("rekanan Aktif: sekaligus outlet dilepas = kembali ke verifikasi tanpa membatalkan dokumen; 3504 setelah konfirmasi tampil di formulir", async () => {
    const aktif = detailAktif();
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => gagal(409, RC.dataRekananBerubah));
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(aktif), ubah })} />);
    fireEvent.click(await screen.findByRole("checkbox", { name: /sekaligus outlet/ }));
    expect(await screen.findByText("Rekanan akan kembali ke Menunggu verifikasi")).toBeTruthy();
    expect(screen.getByText(/Dokumen izin tetap disetujui/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan dan verifikasi ulang" }));
    expect(await screen.findByText("Data rekanan sudah berubah")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(ubah.mock.calls[0]?.[1]).toMatchObject({ also_outlet: false, konfirmasiVerifikasiUlang: true });
    expect(router.push).not.toHaveBeenCalled();
  });

  // trace: TD-764 / KEPUTUSAN-1832 (Menunggu verifikasi ulang: sumber sistem terkunci, penjelasan; tanpa dialog)
  test("rekanan yang dikembalikan ke verifikasi: sumber sistem terkunci, jenis dapat diperbaiki tanpa dialog konfirmasi", async () => {
    const ulang = detail({ reverification_requested_at: LAMPAU, editable_fields: [...FIELD_AKTIF] });
    const ubah = vi.fn<KlienPendaftaranRekanan["ubah"]>(() => ok(ulang));
    render(<FormUbahRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(ulang), ubah })} />);
    expect(await screen.findByText("Verifikasi ulang rekanan yang pernah Aktif")).toBeTruthy();
    expect(within(screen.getByRole("group", { name: "Data layanan rekanan berasal dari" })).getByText("Terkunci")).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: /^Laboratorium/ }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => { expect(router.push).toHaveBeenCalledWith(`/pendaftaran-rekanan/${REKANAN}?diubah=1`); });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(ubah.mock.calls[0]?.[1]).not.toHaveProperty("konfirmasiVerifikasiUlang");
  });
});

describe("DetailPendaftaranRekanan: tautan ubah data (TD-656)", () => {
  test("Menunggu verifikasi: tombol Ubah data ke halaman ubah; konfirmasi setelah diubah", async () => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} diubah klien={klien()} />);
    const tautan = await screen.findByRole("link", { name: "Ubah data" });
    expect(tautan.getAttribute("href")).toBe(`/pendaftaran-rekanan/${REKANAN}/ubah`);
    expect(screen.getByText("Data rekanan diperbarui")).toBeTruthy();
  });

  test("Aktif: tombol Ubah data tetap ada (KEPUTUSAN-1823)", async () => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(detailAktif()) })} />);
    expect((await screen.findByRole("link", { name: "Ubah data" })).getAttribute("href")).toBe(`/pendaftaran-rekanan/${REKANAN}/ubah`);
  });

  // trace: TD-764 / KEPUTUSAN-1832 (setelah kembali ke verifikasi: peringatan; rekanan pernah Aktif ditandai dan tidak
  // dapat dihapus, juga setelah Ditolak)
  test("setelah kembali ke verifikasi: peringatan khusus; tanda Verifikasi ulang; tanpa hapus pendaftaran; tanpa pelanggaran a11y", async () => {
    const ulang = detail({ reverification_requested_at: LAMPAU, editable_fields: [...FIELD_AKTIF] });
    const { container } = render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} diubah periksaUlang verifikasiUlang klien={klien({ detail: () => ok(ulang) })} />);
    expect(await screen.findByText("Rekanan kembali ke Menunggu verifikasi")).toBeTruthy();
    expect(screen.getByText(/Periksa ulang setiap dokumen izin/)).toBeTruthy();
    expect(screen.queryByText("Data rekanan diperbarui, dokumen perlu diperiksa ulang")).toBeNull();
    expect(screen.queryByText("Data rekanan diperbarui")).toBeNull();
    expect(screen.getByText("Verifikasi ulang")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Hapus pendaftaran" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
    cleanup();
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(ulang) })} />);
    expect(await screen.findByText("Verifikasi ulang rekanan yang pernah Aktif")).toBeTruthy();
    cleanup();
    render(
      <DetailPendaftaranRekanan
        csrfToken="t"
        partnerId={REKANAN}
        klien={klien({ detail: () => ok(detail({ lifecycle_status: "rejected", status_reason: "Izin tidak cocok", reverification_requested_at: LAMPAU, editable_fields: [] })) })}
      />,
    );
    expect(await screen.findByText("Pendaftaran ditolak")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Hapus pendaftaran" })).toBeNull();
  });

  test("setelah perubahan yang mengembalikan dokumen: peringatan periksa ulang, bukan konfirmasi biasa", async () => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} diubah periksaUlang klien={klien()} />);
    expect(await screen.findByText("Data rekanan diperbarui, dokumen perlu diperiksa ulang")).toBeTruthy();
    expect(screen.queryByText("Data rekanan diperbarui")).toBeNull();
  });

  test("Nonaktif dan Ditolak: tanpa tombol Ubah data", async () => {
    for (const lifecycle_status of ["inactive", "rejected"] as const) {
      render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(detail({ lifecycle_status, editable_fields: [] })) })} />);
      await screen.findByRole("heading", { level: 1, name: "Klinik Sehat Sentosa" });
      expect(screen.queryByRole("link", { name: "Ubah data" })).toBeNull();
      cleanup();
    }
  });
});

// trace: bo34 (galat server di DetailPendaftaranRekanan disimpan sebagai objek dan tampil lewat PesanGalat; 401 = "Masuk lagi")
describe("DetailPendaftaranRekanan: galat server lewat PesanGalat (bo34)", () => {
  const dokumenDisetujui = detail().license_documents.map((x) => ({ ...x, review_status: "approved" as const }));

  test.each([
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
  ] as const)("setujui dokumen gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const periksaDokumen = () => gagal(status, kode);
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ periksaDokumen })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Setujui dokumen izin usaha 1" }));
    const alert = (await screen.findByText("Pemeriksaan tidak tersimpan")).closest<HTMLElement>("[role='alert']") ?? document.body;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    if (ada) {
      expect(within(alert).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toContain("/auth/login?return_to=");
      expect(alert.textContent).toContain("Sesi Anda berakhir");
    }
  });

  test.each([
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
  ] as const)("verifikasi gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    const d = detail({ license_documents: dokumenDisetujui });
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ detail: () => ok(d), putuskan: () => gagal(status, kode) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Verifikasi rekanan" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Verifikasi rekanan" }));
    await within(dialog).findByText("Rekanan belum dapat diverifikasi");
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
  });

  test.each([
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
  ] as const)("tolak pendaftaran gagal %s: tautan Masuk lagi = %s", async (status, kode, ada) => {
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ putuskan: () => gagal(status, kode) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tolak pendaftaran" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan penolakan"), { target: { value: "Izin tidak sesuai" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pendaftaran" }));
    await within(dialog).findByText("Keputusan tidak tersimpan");
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
  });

  test("negatif: validasi isian (alasan kosong) dan 422 isian tidak memakai Alert galat maupun tautan Masuk lagi", async () => {
    const putuskan = () => gagal(422, "1001", [{ field: "reason", message: "Alasan paling banyak 500 karakter tanpa karakter kontrol" }]);
    render(<DetailPendaftaranRekanan csrfToken="t" partnerId={REKANAN} klien={klien({ putuskan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tolak pendaftaran" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pendaftaran" }));
    expect(await within(dialog).findByText("Tulis alasan penolakan.")).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText("Alasan penolakan"), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak pendaftaran" }));
    expect(await within(dialog).findByText(/paling banyak 500 karakter/)).toBeTruthy();
    expect(within(dialog).queryByText("Keputusan tidak tersimpan")).toBeNull();
    expect(screen.queryByRole("link", { name: "Masuk lagi" })).toBeNull();
  });
});
