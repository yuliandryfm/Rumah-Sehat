import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienPesananKorporat,
  galatPesanan,
  type DetailPesananKorporat as Detail,
  type HasilJadwal,
  type KlienPesananKorporat,
  type PesananKorporat,
} from "../../lib/pesanan-korporat/klien.ts";
import {
  formatJadwal,
  keteranganIntegrasi,
  labelStatusIntegrasi,
  penandaPenerusan,
  saringanStatusDariUrl,
  susunWaktuMulai,
  teksTanpaIntegrasi,
} from "../../lib/pesanan-korporat/model.ts";
import { DaftarPesananKorporat } from "./DaftarPesananKorporat.tsx";
import { DetailPesananKorporat } from "./DetailPesananKorporat.tsx";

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

const pesanan = (o: Partial<PesananKorporat> = {}): PesananKorporat => ({
  corporate_order_id: ID,
  created_at: "2027-01-05T02:00:00Z",
  status: "paid_awaiting_schedule",
  corporate_client_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  company_legal_name: "PT Contoh Sejahtera",
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "onsite",
  onsite_address: "Jl. Contoh Raya No. 10, Denpasar",
  participant_count: 25,
  partner_integration: { status: "active", outbound_configured: true, forwarded_automatically: true },
  schedule_starts_at: null,
  schedule_time_zone: null,
  ...o,
});

const detail = (o: Partial<PesananKorporat> = {}, d: Partial<Detail> = {}): Detail => ({
  order: pesanan(o),
  partner_time_zone: "Asia/Makassar",
  schedule: null,
  status_history: [
    { status: "awaiting_payment", changed_at: "2027-01-05T02:00:00Z" },
    { status: "paid_awaiting_schedule", changed_at: "2027-01-06T03:00:00Z" },
  ],
  ...d,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienPesananKorporat>): KlienPesananKorporat => ({ daftar: tidakDipakai, detail: tidakDipakai, jadwalkan: tidakDipakai, ...o });
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien pesanan korporat backoffice", () => {
  test("status integrasi DD A5.1; hanya Aktif yang diteruskan otomatis; saringan URL hanya kode UP-80", () => {
    expect(["not_started", "testing", "active", "disrupted", "inactive", "x"].map(labelStatusIntegrasi)).toEqual([
      "Belum",
      "Uji",
      "Aktif",
      "Terganggu",
      "Nonaktif",
      "Belum diketahui",
    ]);
    // Aktif tanpa konfigurasi keluar: sebab tampil "belum dikonfigurasi", bukan status Aktif saja.
    const tanpaKonfig = { status: "active", outbound_configured: false, forwarded_automatically: false };
    expect(keteranganIntegrasi(tanpaKonfig)).toBe("Integrasi belum dikonfigurasi");
    expect(keteranganIntegrasi({ status: "testing", outbound_configured: true, forwarded_automatically: false })).toBe("Integrasi: Uji");
    expect(teksTanpaIntegrasi("Klinik A", tanpaKonfig)).toBe(
      "Integrasi Klinik A berstatus Aktif tetapi belum dikonfigurasi (alamat penerima pesan atau klien integrasi belum aktif). Pesanan ini dan jadwalnya tidak diteruskan otomatis ke sistem klinik. Hubungi klinik secara manual dan kirimkan daftar peserta.",
    );
    expect(penandaPenerusan(true)).toEqual({ label: "Diteruskan otomatis", tone: "success" });
    expect(penandaPenerusan(false)).toEqual({ label: "Tidak diteruskan otomatis", tone: "warning" });
    expect(saringanStatusDariUrl("paid_awaiting_schedule")).toBe("paid_awaiting_schedule");
    expect([undefined, "", "lunas", ["scheduled"]].map(saringanStatusDariUrl)).toEqual([undefined, undefined, undefined, undefined]);
  });

  test("waktu mulai disusun di zona klinik (AB-40); zona tak dikenal dan isian rusak = null", () => {
    expect(susunWaktuMulai("2027-01-20", "09:00", "Asia/Makassar")).toBe("2027-01-20T09:00:00+08:00");
    expect(susunWaktuMulai("2027-01-20", "09:00", "Asia/Jakarta")).toBe("2027-01-20T09:00:00+07:00");
    expect(susunWaktuMulai("2027-01-20", "09:00", "Asia/Jayapura")).toBe("2027-01-20T09:00:00+09:00");
    expect(susunWaktuMulai("2027-01-20", "09:00", "Europe/Berlin")).toBeNull();
    expect(susunWaktuMulai("", "09:00", "Asia/Jakarta")).toBeNull();
    expect(susunWaktuMulai("2027-01-20", "", "Asia/Jakarta")).toBeNull();
    expect(susunWaktuMulai("2027-02-31", "09:00", "Asia/Jakarta")).toBeNull();
    expect(formatJadwal("2027-01-20T01:00:00Z", "Asia/Makassar")).toMatch(/20 Januari 2027 · 09\.00 WITA$/);
  });

  test("daftar, detail, dan jadwal lewat BFF dengan token CSRF", async () => {
    const dipanggil: string[] = [];
    const hasil: HasilJadwal = {
      corporate_order_id: ID,
      status: "scheduled",
      schedule: { starts_at: "2027-01-20T01:00:00Z", time_zone: "Asia/Makassar", location_address: "Jl. Contoh", scheduled_at: "2027-01-07T01:00:00Z" },
    };
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      const badan = r.method === "PUT" ? await r.text() : "";
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"} ${badan}`.trim());
      if (r.method === "PUT") return json(200, amplop(hasil));
      return u.pathname.endsWith("corporate-orders") ? json(200, amplopDaftar([pesanan()], { has_more: false })) : json(200, amplop(detail()));
    });
    const k = buatKlienPesananKorporat("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar("paid_awaiting_schedule");
    expect(h.ok && h.data.items).toEqual([pesanan()]);
    expect((await k.detail(ID)).ok).toBe(true);
    expect((await k.jadwalkan(ID, "2027-01-20T09:00:00+08:00")).ok).toBe(true);
    expect(dipanggil).toEqual([
      "GET /bff/backoffice/v1/corporate-orders?limit=20&status=paid_awaiting_schedule csrf=c",
      `GET /bff/backoffice/v1/corporate-orders/${ID} csrf=c`,
      `PUT /bff/backoffice/v1/corporate-orders/${ID}/schedule csrf=c {"starts_at":"2027-01-20T09:00:00+08:00"}`,
    ]);
  });

  test("negatif: 3175, 3005, 403 punya teks sendiri; 422 membawa pesan isian; galat jaringan 503", async () => {
    expect(galatPesanan(409, amplopGalat(RC.pesananBelumLunas)).pesan).toMatch(/belum lunas/);
    expect(galatPesanan(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/sudah tidak dapat dijadwalkan/);
    expect(galatPesanan(403, amplopGalat(RC.tidakDiizinkan)).pesan).toBe("Menu ini hanya untuk sub-peran Layanan Pelanggan.");
    const g = galatPesanan(422, {
      metadata: { rc: "1001", message: "Data tidak valid", errors: [{ field: "starts_at", code: "not_in_future", message: "Waktu mulai harus setelah saat ini" }] },
      data: {},
    });
    expect(g.isian).toEqual({ starts_at: "Waktu mulai harus setelah saat ini" });
    const k = buatKlienPesananKorporat("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect(await k.daftar()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("DaftarPesananKorporat", () => {
  test("klinik tanpa integrasi aktif ditandai 'Tidak diteruskan otomatis' dengan status integrasinya; tanpa pelanggaran a11y", async () => {
    const daftar = vi.fn(() =>
      ok({
        items: [
          pesanan(),
          pesanan({
            corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e",
            company_legal_name: "PT Sentosa Abadi",
            partner_name: "Klinik Harapan",
            partner_integration: { status: "not_started", outbound_configured: false, forwarded_automatically: false },
            status: "scheduled",
            schedule_starts_at: "2027-01-20T01:00:00Z",
            schedule_time_zone: "Asia/Makassar",
          }),
          pesanan({
            corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2f",
            company_legal_name: "PT Belum Terhubung",
            partner_name: "Klinik Aktif Tanpa Webhook",
            partner_integration: { status: "active", outbound_configured: false, forwarded_automatically: false },
          }),
        ],
        hasMore: false,
        nextCursor: null,
      }),
    );
    const { container } = render(<DaftarPesananKorporat csrfToken="c" status="paid_awaiting_schedule" klien={klien({ daftar })} />);
    await screen.findByText("PT Sentosa Abadi");
    expect(daftar).toHaveBeenCalledWith("paid_awaiting_schedule", undefined);
    const baris = screen.getByText("PT Sentosa Abadi").closest("tr");
    if (baris === null) throw new Error("baris tidak ada");
    expect(within(baris).getByText("Tidak diteruskan otomatis")).toBeTruthy();
    expect(within(baris).getByText("Integrasi: Belum")).toBeTruthy();
    expect(within(baris).getByText(/09\.00 WITA/)).toBeTruthy();
    const barisAktif = screen.getByText("PT Contoh Sejahtera").closest("tr");
    if (barisAktif === null) throw new Error("baris tidak ada");
    expect(within(barisAktif).getByText("Diteruskan otomatis")).toBeTruthy();
    const barisTanpaKonfig = screen.getByText("PT Belum Terhubung").closest("tr");
    if (barisTanpaKonfig === null) throw new Error("baris tidak ada");
    expect(within(barisTanpaKonfig).getByText("Tidak diteruskan otomatis")).toBeTruthy();
    expect(within(barisTanpaKonfig).getByText("Integrasi belum dikonfigurasi")).toBeTruthy();
    expect(screen.getByText(/2 pesanan di daftar ini dilaksanakan klinik yang integrasinya tidak Aktif atau belum dikonfigurasi/)).toBeTruthy();
    expect(screen.getByRole("link", { name: "PT Contoh Sejahtera" }).getAttribute("href")).toBe(`/pesanan-korporat/${ID}`);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("semua klinik terintegrasi: tanpa pemberitahuan; ganti saringan memuat ulang", async () => {
    const daftar = vi.fn(() => ok({ items: [pesanan()], hasMore: false, nextCursor: null }));
    render(<DaftarPesananKorporat csrfToken="c" klien={klien({ daftar })} />);
    await screen.findByText("PT Contoh Sejahtera");
    expect(screen.queryByText("Ada pesanan yang tidak diteruskan otomatis")).toBeNull();
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "scheduled" } });
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("scheduled", undefined);
    });
  });

  test("negatif: galat daftar tampil sebagai pesan, bukan isi respons", async () => {
    const daftar = vi.fn(() => Promise.resolve(galatPesanan(403, amplopGalat(RC.tidakDiizinkan))));
    render(<DaftarPesananKorporat csrfToken="c" klien={klien({ daftar })} />);
    expect(await screen.findByText("Menu ini hanya untuk sub-peran Layanan Pelanggan.")).toBeTruthy();
  });
});

describe("DetailPesananKorporat", () => {
  test("klinik belum terintegrasi: pemberitahuan netral; jadwal diisi di zona klinik dan dikonfirmasi sebelum disimpan", async () => {
    const tanpa = detail({ partner_integration: { status: "disrupted", outbound_configured: true, forwarded_automatically: false } });
    const terjadwal = detail(
      { status: "scheduled", partner_integration: { status: "disrupted", outbound_configured: true, forwarded_automatically: false } },
      { schedule: { starts_at: "2099-01-20T01:00:00Z", time_zone: "Asia/Makassar", location_address: "Jl. Contoh Raya No. 10, Denpasar", scheduled_at: "2027-01-07T01:00:00Z" } },
    );
    const muat = vi.fn().mockReturnValueOnce(ok(tanpa)).mockReturnValue(ok(terjadwal));
    const jadwalkan = vi.fn(() =>
      ok<HasilJadwal>({ corporate_order_id: ID, status: "scheduled", schedule: terjadwal.schedule ?? { starts_at: "", time_zone: "", location_address: "", scheduled_at: "" } }),
    );
    const { container } = render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: muat, jadwalkan })} />);
    expect(await screen.findByText("Klinik belum terintegrasi")).toBeTruthy();
    expect(
      screen.getByText("Status integrasi Klinik Sehat Sentosa: Terganggu. Pesanan ini dan jadwalnya tidak diteruskan otomatis ke sistem klinik. Hubungi klinik secara manual dan kirimkan daftar peserta."),
    ).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);

    // Negatif: tanpa isian = galat isian, API tidak dipanggil.
    fireEvent.click(screen.getByRole("button", { name: "Tetapkan jadwal" }));
    expect(await screen.findByText("Isi tanggal dan jam mulai pelaksanaan.")).toBeTruthy();
    // Negatif: waktu lampau ditolak di layar.
    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan"), { target: { value: "2020-01-01" } });
    fireEvent.change(screen.getByLabelText("Jam mulai (WITA)"), { target: { value: "09:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Tetapkan jadwal" }));
    expect(await screen.findByText("Waktu mulai harus setelah saat ini.")).toBeTruthy();
    expect(jadwalkan).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan"), { target: { value: "2099-01-20" } });
    fireEvent.change(screen.getByLabelText("Jam mulai (WITA)"), { target: { value: "09:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Tetapkan jadwal" }));
    expect(await screen.findByText(/Jadwal ini tidak diteruskan otomatis ke sistem klinik; hubungi klinik secara manual\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan jadwal" }));
    await waitFor(() => {
      expect(jadwalkan).toHaveBeenCalledWith(ID, "2099-01-20T09:00:00+08:00");
    });
    expect(await screen.findByText(/Pesanan kini Terjadwal/)).toBeTruthy();
    expect(screen.getByText(/09\.00 WITA/, { selector: "dd" })).toBeTruthy();
  });

  test("klinik terintegrasi Aktif: tanpa pemberitahuan; pesanan belum lunas tidak dapat dijadwalkan", async () => {
    const muat = vi.fn(() => ok(detail({ status: "awaiting_payment" }, { status_history: [{ status: "awaiting_payment", changed_at: "2027-01-05T02:00:00Z" }] })));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: muat })} />);
    expect(await screen.findByText("Pesanan belum lunas. Jadwal dapat ditetapkan setelah invoice lunas.")).toBeTruthy();
    expect(screen.queryByText("Klinik belum terintegrasi")).toBeNull();
    expect(screen.queryByRole("button", { name: "Tetapkan jadwal" })).toBeNull();
  });

  test("negatif: 409 3175 dari server tampil sebagai galat aksi; 404 = halaman tidak ditemukan", async () => {
    const jadwalkan = vi.fn(() => Promise.resolve(galatPesanan(409, amplopGalat(RC.pesananBelumLunas))));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail()), jadwalkan })} />);
    await screen.findByRole("button", { name: "Tetapkan jadwal" });
    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan"), { target: { value: "2099-01-20" } });
    fireEvent.change(screen.getByLabelText("Jam mulai (WITA)"), { target: { value: "10:30" } });
    fireEvent.click(screen.getByRole("button", { name: "Tetapkan jadwal" }));
    fireEvent.click(await screen.findByRole("button", { name: "Simpan jadwal" }));
    expect(await screen.findByText("Pesanan belum lunas, jadi belum dapat dijadwalkan.")).toBeTruthy();
    cleanup();
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => Promise.resolve(galatPesanan(404, amplopGalat(RC.tidakDitemukan))) })} />);
    expect(await screen.findByText("Pesanan tidak ditemukan")).toBeTruthy();
  });

  test("zona klinik tidak dikenal: isian jadwal tidak tampil (tidak menebak offset)", async () => {
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail({}, { partner_time_zone: "Europe/Berlin" })) })} />);
    expect(await screen.findByText("Zona waktu klinik tidak dikenal")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Tetapkan jadwal" })).toBeNull();
  });
});
