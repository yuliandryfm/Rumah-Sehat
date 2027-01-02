import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienPesananKorporat,
  galatPesanan,
  type DaftarKehadiran,
  type DetailPesananKorporat as Detail,
  type HasilJadwal,
  type KlienPesananKorporat,
  type PesananKorporat,
} from "../../lib/pesanan-korporat/klien.ts";
import {
  cariNomorSah,
  formatJadwal,
  keteranganIntegrasi,
  labelSebabUbahJadwal,
  labelStatusIntegrasi,
  penandaPenerusan,
  penandaTindakLanjut,
  saringanStatusDariUrl,
  susunWaktuMulai,
  teksTanpaIntegrasi,
} from "../../lib/pesanan-korporat/model.ts";
import { DaftarPesananKorporat } from "./DaftarPesananKorporat.tsx";
import { DetailPesananKorporat } from "./DetailPesananKorporat.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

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
  forwarding_issue: null,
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
  schedule_changes: [],
  ...d,
});

/** Sel desktop baris `baris` di bawah judul kolom `judul` (di ponsel isinya diulang berlabel di ringkasan, TD-1540). */
function sel(baris: HTMLElement, judul: string): HTMLElement {
  const kepala = [...(baris.closest("table")?.querySelectorAll("thead th") ?? [])].map((k) => k.textContent.trim());
  const i = kepala.indexOf(judul);
  const s = baris.children[i];
  if (i < 0 || !(s instanceof HTMLElement)) throw new Error(`kolom ${judul} tidak ada`);
  return s;
}

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const REF_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31";
const REF_B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a32";
const daftarKehadiran = (o: Partial<DaftarKehadiran> = {}): DaftarKehadiran => ({
  counts: { total: 2, attended: 1, absent: 0, not_recorded: 1 },
  recordable: true,
  items: [
    {
      participant_ref: REF_A,
      full_name: "Andi Pratama",
      birth_date: "1990-04-12",
      employee_number: "EMP-001",
      attendance_status: "attended",
      recorded_by: "partner",
      identity_confirmed: true,
      recorded_at: "2027-01-20T02:15:00Z",
    },
    {
      participant_ref: REF_B,
      full_name: "Bunga Lestari",
      birth_date: "1992-08-01",
      employee_number: null,
      attendance_status: "not_recorded",
      recorded_by: null,
      identity_confirmed: false,
      recorded_at: null,
    },
  ],
  next_cursor: null,
  has_more: false,
  ...o,
});
const tanpaHadir = { total: 2, attended: 0, absent: 0, not_recorded: 2 };
const klien = (o: Partial<KlienPesananKorporat>): KlienPesananKorporat => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  jadwalkan: tidakDipakai,
  kehadiran: () => ok(daftarKehadiran()),
  catatKehadiran: tidakDipakai,
  catatRingkasan: tidakDipakai,
  ubahJadwal: tidakDipakai,
  ...o,
});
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
      schedule: {
        starts_at: "2027-01-20T01:00:00Z",
        time_zone: "Asia/Makassar",
        location_address: "Jl. Contoh",
        scheduled_at: "2027-01-07T01:00:00Z",
        revision: 0,
        changed_at: null,
      },
    };
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      const badan = r.method === "GET" ? "" : await r.text();
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"} ${badan}`.trim());
      if (r.method !== "GET") return json(200, amplop(hasil));
      return u.pathname.endsWith("corporate-orders") ? json(200, amplopDaftar([pesanan()], { has_more: false })) : json(200, amplop(detail()));
    });
    const k = buatKlienPesananKorporat("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar("paid_awaiting_schedule");
    expect(h.ok && h.data.items).toEqual([pesanan()]);
    expect((await k.detail(ID)).ok).toBe(true);
    expect((await k.jadwalkan(ID, "2027-01-20T09:00:00+08:00")).ok).toBe(true);
    expect((await k.ubahJadwal(ID, "2027-01-27T10:00:00+08:00", "clinic_declined", 0)).ok).toBe(true);
    expect(dipanggil).toEqual([
      "GET /bff/backoffice/v1/corporate-orders?limit=20&status=paid_awaiting_schedule csrf=c",
      `GET /bff/backoffice/v1/corporate-orders/${ID} csrf=c`,
      `PUT /bff/backoffice/v1/corporate-orders/${ID}/schedule csrf=c {"starts_at":"2027-01-20T09:00:00+08:00"}`,
      `POST /bff/backoffice/v1/corporate-orders/${ID}/schedule-changes csrf=c {"starts_at":"2027-01-27T10:00:00+08:00","reason_code":"clinic_declined","expected_revision":0}`,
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

  test("perubahan jadwal: sebab berkode berlabel; 3005/3175/3157 punya teks sendiri; penanda tindak lanjut gagal-tertutup", async () => {
    expect(["clinic_declined", "company_request", "lain"].map(labelSebabUbahJadwal)).toEqual([
      "Klinik menolak atau tidak dapat melaksanakan",
      "Permintaan perusahaan",
      "Sebab tidak dikenal",
    ]);
    expect(penandaTindakLanjut(null)).toBeNull();
    expect(penandaTindakLanjut(undefined)).toBeNull();
    expect(penandaTindakLanjut("delivery_abandoned")?.keterangan).toBe("Pesan ke klinik dihentikan tanpa diterima");
    expect(penandaTindakLanjut("delivery_failing")?.keterangan).toBe("Klinik belum menerima pesan sejak 30 menit atau lebih");
    expect(penandaTindakLanjut("kode_baru")?.label).toBe("Perlu tindak lanjut");
    const gagal = (status: number, kode: string) =>
      buatKlienPesananKorporat("c", { fetch: (() => json(status, amplopGalat(kode))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" }).ubahJadwal(
        ID,
        "2027-01-27T10:00:00+08:00",
        "company_request",
        1,
      );
    expect(await gagal(409, RC.konflikStatus)).toMatchObject({ ok: false, pesan: expect.stringMatching(/baru saja diubah orang lain/) as unknown });
    expect(await gagal(409, RC.pesananBelumLunas)).toMatchObject({ pesan: expect.stringMatching(/tidak berstatus Lunas/) as unknown });
    expect(await gagal(409, RC.penutupanMenunggu)).toMatchObject({ pesan: expect.stringMatching(/ditutup manual oleh Keuangan/) as unknown });
    expect(await gagal(403, RC.tidakDiizinkan)).toMatchObject({ pesan: "Menu ini hanya untuk sub-peran Layanan Pelanggan." });
  });
});

/** Menekan Enter di kotak cari: kirim formulir pencarian yang memuatnya. */
function kirimFormulir(kotak: HTMLElement): void {
  const form = kotak.closest("form");
  if (form === null) throw new Error("kotak cari tidak berada di dalam formulir");
  fireEvent.submit(form);
}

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
    expect(daftar).toHaveBeenCalledWith("paid_awaiting_schedule", undefined, undefined);
    const baris = screen.getByText("PT Sentosa Abadi").closest("tr");
    if (baris === null) throw new Error("baris tidak ada");
    expect(within(sel(baris, "Penerusan ke klinik")).getByText("Tidak diteruskan otomatis")).toBeTruthy();
    expect(within(sel(baris, "Penerusan ke klinik")).getByText("Integrasi: Belum")).toBeTruthy();
    expect(within(sel(baris, "Jadwal")).getByText(/09\.00 WITA/)).toBeTruthy();
    const barisAktif = screen.getByText("PT Contoh Sejahtera").closest("tr");
    if (barisAktif === null) throw new Error("baris tidak ada");
    expect(within(sel(barisAktif, "Penerusan ke klinik")).getByText("Diteruskan otomatis")).toBeTruthy();
    const barisTanpaKonfig = screen.getByText("PT Belum Terhubung").closest("tr");
    if (barisTanpaKonfig === null) throw new Error("baris tidak ada");
    expect(within(sel(barisTanpaKonfig, "Penerusan ke klinik")).getByText("Tidak diteruskan otomatis")).toBeTruthy();
    expect(within(sel(barisTanpaKonfig, "Penerusan ke klinik")).getByText("Integrasi belum dikonfigurasi")).toBeTruthy();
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
      expect(daftar).toHaveBeenLastCalledWith("scheduled", undefined, undefined);
    });
  });

  test("pesan ke klinik tidak diterima: baris ditandai 'Perlu tindak lanjut' dan jumlahnya diberitahukan; tanpa pelanggaran a11y", async () => {
    const daftar = vi.fn(() =>
      ok({
        items: [
          pesanan({
            status: "scheduled",
            schedule_starts_at: "2099-01-20T01:00:00Z",
            schedule_time_zone: "Asia/Makassar",
            forwarding_issue: "delivery_abandoned",
          }),
          pesanan({ corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e", company_legal_name: "PT Lancar Jaya" }),
        ],
        hasMore: false,
        nextCursor: null,
      }),
    );
    const { container } = render(<DaftarPesananKorporat csrfToken="c" klien={klien({ daftar })} />);
    await screen.findByText("PT Lancar Jaya");
    const baris = screen.getByText("PT Contoh Sejahtera").closest("tr");
    if (baris === null) throw new Error("baris tidak ada");
    expect(within(sel(baris, "Penerusan ke klinik")).getByText("Perlu tindak lanjut")).toBeTruthy();
    expect(within(sel(baris, "Penerusan ke klinik")).getByText("Pesan ke klinik dihentikan tanpa diterima")).toBeTruthy();
    const lancar = screen.getByText("PT Lancar Jaya").closest("tr");
    if (lancar === null) throw new Error("baris tidak ada");
    expect(within(lancar).queryByText("Perlu tindak lanjut")).toBeNull();
    expect(screen.getByText(/^1 pesanan di daftar ini belum diterima sistem klinik/)).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: TD-850 (nomor pesanan tampil dan dapat dicari di layar pesanan korporat Back Office; padanan TD-910 sisi HR)
  test("nomor pesanan tampil di bawah nama perusahaan; pesanan lama tanpa nomor tidak menampilkan baris nomor", async () => {
    const daftar = vi.fn(() =>
      ok({
        items: [
          pesanan({ order_number: "PK-261220-7K3QXP" }),
          pesanan({ corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d", company_legal_name: "PT Lama Abadi", order_number: null }),
        ],
        hasMore: false,
        nextCursor: null,
      }),
    );
    render(<DaftarPesananKorporat csrfToken="c" klien={klien({ daftar })} />);
    const baris = (await screen.findByText("PK-261220-7K3QXP")).closest("th");
    expect(baris?.textContent).toContain("PT Contoh Sejahtera");
    expect(baris?.textContent).toContain("Paket MCU dasar");
    expect(within(screen.getByRole("rowheader", { name: /PT Lama Abadi/ })).queryByText(/^PK-/)).toBeNull();
  });

  test("cari nomor: huruf kecil dan spasi dikirim apa adanya ke server (server yang menaikkan huruf), digabung dengan saringan status", async () => {
    const daftar = vi.fn(() => ok({ items: [pesanan({ order_number: "PK-261220-7K3QXP" })], hasMore: false, nextCursor: null }));
    render(<DaftarPesananKorporat csrfToken="c" jedaCari={1} klien={klien({ daftar })} />);
    await screen.findByText("PK-261220-7K3QXP");
    expect(daftar).toHaveBeenLastCalledWith(undefined, undefined, undefined);
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "scheduled" } });
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("scheduled", undefined, undefined);
    });
    fireEvent.change(screen.getByRole("searchbox", { name: "Nomor pesanan" }), { target: { value: " 7k3qxp " } });
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("scheduled", undefined, "7k3qxp");
    });
    // Mengosongkan kotak mengembalikan daftar tanpa pencarian.
    fireEvent.change(screen.getByRole("searchbox", { name: "Nomor pesanan" }), { target: { value: "" } });
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("scheduled", undefined, undefined);
    });
  });

  test("cari nomor: Enter mengirim seketika; hasil kosong = keadaan kosong khusus nomor; 'Muat lebih banyak' mempertahankan nomor", async () => {
    const daftar = vi.fn((_s?: string, cursor?: string, nomor?: string) =>
      ok(
        nomor === "PK-000000-000000"
          ? { items: [], hasMore: false, nextCursor: null }
          : { items: [pesanan({ order_number: "PK-261220-7K3QXP" })], hasMore: cursor === undefined, nextCursor: cursor === undefined ? "k2" : null },
      ),
    );
    render(<DaftarPesananKorporat csrfToken="c" jedaCari={60_000} klien={klien({ daftar })} />);
    await screen.findByText("PK-261220-7K3QXP");
    const kotak = screen.getByRole("searchbox", { name: "Nomor pesanan" });
    fireEvent.change(kotak, { target: { value: "PK-261220" } });
    kirimFormulir(kotak);
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(undefined, undefined, "PK-261220");
    });
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(undefined, "k2", "PK-261220");
    });
    fireEvent.change(kotak, { target: { value: "PK-000000-000000" } });
    kirimFormulir(kotak);
    expect(await screen.findByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeTruthy();
  });

  test("negatif: teks yang pasti bukan nomor (karakter pola, spasi di tengah, lebih dari 16 karakter) tidak dikirim; petunjuk tampil", async () => {
    expect(["", "  ", "7K3QXP", "PK-261220-7K3QXP", " pk-261220 "].map(cariNomorSah)).toEqual([true, true, true, true, true]);
    expect(["PK%", "PK_1", "PK 26", "PK-261220-7K3QXPX", "Ä7K3", "<b>"].map(cariNomorSah)).toEqual([false, false, false, false, false, false]);
    const daftar = vi.fn(() => ok({ items: [pesanan({ order_number: "PK-261220-7K3QXP" })], hasMore: false, nextCursor: null }));
    render(<DaftarPesananKorporat csrfToken="c" jedaCari={1} klien={klien({ daftar })} />);
    await screen.findByText("PK-261220-7K3QXP");
    const kotak = screen.getByRole("searchbox", { name: "Nomor pesanan" });
    fireEvent.change(kotak, { target: { value: "PK%" } });
    kirimFormulir(kotak);
    expect(await screen.findByText("Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.")).toBeTruthy();
    expect(kotak.getAttribute("aria-invalid")).toBe("true");
    await new Promise((r) => setTimeout(r, 30));
    expect(daftar).toHaveBeenCalledTimes(1);
  });

  test("negatif: klien membuang q kosong; q dikirim sebagai parameter ter-encode (bukan disisipkan ke jalur)", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      dipanggil.push(new URL(r.url).pathname + new URL(r.url).search);
      return json(200, amplopDaftar([], { has_more: false }));
    });
    const k = buatKlienPesananKorporat("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    await k.daftar(undefined, undefined, "   ");
    await k.daftar("scheduled", "kur", "PK-261220");
    expect(dipanggil).toEqual([
      "/bff/backoffice/v1/corporate-orders?limit=20",
      "/bff/backoffice/v1/corporate-orders?limit=20&status=scheduled&q=PK-261220&cursor=kur",
    ]);
  });

  // trace: TD-1540 (tabel pesanan korporat di ponsel 390 px, pola tabel ringkas KEPUTUSAN-2621)
  test("ponsel: Perusahaan dan paket serta Status tetap; klinik, penerusan, peserta, dan jadwal berlabel di bawah sel utama", async () => {
    const daftar = vi.fn(() =>
      ok({
        items: [
          pesanan({
            order_number: "PK-261220-7K3QXP",
            status: "scheduled",
            schedule_starts_at: "2027-01-20T01:00:00Z",
            schedule_time_zone: "Asia/Makassar",
            forwarding_issue: "delivery_abandoned",
          }),
          pesanan({
            corporate_order_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e",
            company_legal_name: "PT Sentosa Abadi",
            partner_name: "Klinik Harapan",
            partner_integration: { status: "not_started", outbound_configured: false, forwarded_automatically: false },
          }),
        ],
        hasMore: false,
        nextCursor: null,
      }),
    );
    const { container } = render(<DaftarPesananKorporat csrfToken="c" klien={klien({ daftar })} />);
    const tabel = await screen.findByRole("table", { name: "Pesanan korporat semua perusahaan" });
    periksaTabelRingkas(tabel, {
      tetap: ["Perusahaan dan paket", "Status"],
      sembunyi: ["Klinik pelaksana", "Penerusan ke klinik", "Peserta", "Jadwal"],
      label: ["Klinik", "Penerusan", "Peserta", "Jadwal"],
    });
    const [pertama, kedua] = [...tabel.querySelectorAll("tbody tr")];
    const ringkas1 = pertama?.querySelector(".rs-ringkas-ponsel");
    const ringkas2 = kedua?.querySelector(".rs-ringkas-ponsel");
    // Penanda "Perlu tindak lanjut" tetap terbaca di ponsel (mendahului penanda integrasi), begitu juga jadwal zona klinik.
    expect(ringkas1?.textContent).toContain("KlinikKlinik Sehat Sentosa");
    expect(ringkas1?.textContent).toContain("Perlu tindak lanjut");
    expect(ringkas1?.textContent).not.toContain("Diteruskan otomatis");
    expect(ringkas1?.textContent).toMatch(/Peserta25/);
    expect(ringkas1?.textContent).toMatch(/09\.00 WITA/);
    expect(ringkas2?.textContent).toContain("Tidak diteruskan otomatis");
    expect(ringkas2?.textContent).toContain("Integrasi: Belum");
    expect(ringkas2?.textContent).toMatch(/Jadwal-$/);
    // Nomor pesanan dan tautan detail tetap di sel utama; status di kolomnya sendiri.
    expect(pertama?.querySelector("th.rs-sel-utama")?.textContent).toContain("PK-261220-7K3QXP");
    expect(pertama?.querySelector("td.rs-sel-status")?.textContent).toMatch(/Terjadwal$/);
    expect(await pelanggaranA11y(container)).toEqual([]);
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
      {
        schedule: {
          starts_at: "2099-01-20T01:00:00Z",
          time_zone: "Asia/Makassar",
          location_address: "Jl. Contoh Raya No. 10, Denpasar",
          scheduled_at: "2027-01-07T01:00:00Z",
          revision: 0,
          changed_at: null,
        },
      },
    );
    const muat = vi.fn().mockReturnValueOnce(ok(tanpa)).mockReturnValue(ok(terjadwal));
    const jadwalkan = vi.fn(() =>
      ok<HasilJadwal>({ corporate_order_id: ID, status: "scheduled", schedule: terjadwal.schedule ?? { starts_at: "", time_zone: "", location_address: "", scheduled_at: "", revision: 0, changed_at: null } }),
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

  const jadwalAwal = {
    starts_at: "2099-01-20T01:00:00Z",
    time_zone: "Asia/Makassar",
    location_address: "Jl. Contoh Raya No. 10, Denpasar",
    scheduled_at: "2027-01-07T01:00:00Z",
    revision: 0,
    changed_at: null,
  };

  test("pesanan Terjadwal: jadwal diubah dengan sebab dan konfirmasi; riwayat perubahan beserta sebab tampil; tanpa pelanggaran a11y", async () => {
    const sebelum = detail({ status: "scheduled" }, { schedule: jadwalAwal });
    const sesudah = detail(
      { status: "scheduled" },
      {
        schedule: { ...jadwalAwal, starts_at: "2099-01-27T02:00:00Z", revision: 1, changed_at: "2027-01-10T03:00:00Z" },
        schedule_changes: [
          {
            revision: 1,
            changed_at: "2027-01-10T03:00:00Z",
            starts_at: "2099-01-27T02:00:00Z",
            previous_starts_at: "2099-01-20T01:00:00Z",
            time_zone: "Asia/Makassar",
            reason_code: "clinic_declined",
          },
        ],
      },
    );
    const muat = vi.fn().mockReturnValueOnce(ok(sebelum)).mockReturnValue(ok(sesudah));
    const ubahJadwal = vi.fn(() => ok<HasilJadwal>({ corporate_order_id: ID, status: "scheduled", schedule: sesudah.schedule ?? jadwalAwal }));
    const { container } = render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: muat, ubahJadwal })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah jadwal" }));
    expect(screen.queryByText(/tidak dapat diubah setelah disimpan/)).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);

    // Negatif: tanpa sebab = galat sebab; waktu sama dengan jadwal sekarang = galat isian; API tidak dipanggil.
    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan baru"), { target: { value: "2099-01-20" } });
    fireEvent.change(screen.getByLabelText("Jam mulai baru (WITA)"), { target: { value: "09:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan" }));
    expect(await screen.findByText("Waktu mulai sama dengan jadwal sekarang.")).toBeTruthy();
    expect(screen.getByText("Pilih sebab perubahan jadwal.")).toBeTruthy();
    expect(ubahJadwal).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan baru"), { target: { value: "2099-01-27" } });
    fireEvent.change(screen.getByLabelText("Jam mulai baru (WITA)"), { target: { value: "10:00" } });
    fireEvent.click(screen.getByLabelText("Klinik menolak atau tidak dapat melaksanakan"));
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan" }));
    expect(await screen.findByText(/Sebab: Klinik menolak atau tidak dapat melaksanakan\. HR dan peserta tertaut diberi tahu\./)).toBeTruthy();
    expect(screen.getByText(/Perubahan diteruskan otomatis ke sistem klinik\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => {
      expect(ubahJadwal).toHaveBeenCalledWith(ID, "2099-01-27T10:00:00+08:00", "clinic_declined", 0);
    });
    expect(await screen.findByText(/Jadwal diubah menjadi .*10\.00 WITA\. HR dan peserta tertaut diberi tahu\./)).toBeTruthy();
    const riwayat = screen.getByRole("list", { name: "Riwayat perubahan jadwal" });
    expect(within(riwayat).getByText(/Sebab: Klinik menolak atau tidak dapat melaksanakan/)).toBeTruthy();
    expect(screen.getByText("Terakhir diubah")).toBeTruthy();
  });

  test("negatif: 3005 saat mengubah jadwal tampil sebagai galat aksi; pesanan Selesai tidak dapat diubah", async () => {
    const ubahJadwal = vi.fn(() => Promise.resolve(galatPesanan(409, amplopGalat(RC.konflikStatus), true)));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail({ status: "scheduled" }, { schedule: jadwalAwal })), ubahJadwal })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah jadwal" }));
    fireEvent.change(screen.getByLabelText("Tanggal pelaksanaan baru"), { target: { value: "2099-02-03" } });
    fireEvent.change(screen.getByLabelText("Jam mulai baru (WITA)"), { target: { value: "08:00" } });
    fireEvent.click(screen.getByLabelText("Permintaan perusahaan"));
    fireEvent.click(screen.getByRole("button", { name: "Lanjutkan" }));
    fireEvent.click(await screen.findByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Jadwal tidak diubah")).toBeTruthy();
    expect(screen.getByText(/baru saja diubah orang lain/)).toBeTruthy();
    cleanup();
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail({ status: "completed" }, { schedule: jadwalAwal })) })} />);
    await screen.findByText("Waktu mulai");
    expect(screen.queryByRole("button", { name: "Ubah jadwal" })).toBeNull();
  });

  test("pesan ke klinik tidak diterima: pemberitahuan tindak lanjut berisi langkah, tanpa isi teknis", async () => {
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(detail({ status: "scheduled", forwarding_issue: "delivery_failing" }, { schedule: jadwalAwal })) })}
      />,
    );
    expect(await screen.findByText("Perlu tindak lanjut: pesan ke klinik belum diterima")).toBeTruthy();
    expect(screen.getByText(/Hubungi Klinik Sehat Sentosa untuk memastikan pesanan dan jadwal diterima\./)).toBeTruthy();
    expect(screen.getByText(/minta Keuangan mengajukan penutupan manual/)).toBeTruthy();
  });
});

describe("kehadiran peserta (US-1912, KEPUTUSAN-1788)", () => {
  const terjadwal = () => detail({ status: "scheduled" });

  // trace: US-1912, KEPUTUSAN-1788 (Layanan Pelanggan mencatat dari laporan klinik; hanya perubahan dikirim)
  test("Layanan Pelanggan mencatat kehadiran: hanya perubahan dikirim, pencatat sistem klinik tampil", async () => {
    const catatKehadiran = vi.fn(() => ok({ recorded_count: 2, unchanged_count: 0 }));
    const { container } = render(
      <DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), catatKehadiran })} />,
    );
    expect(await screen.findByRole("heading", { name: "Kehadiran peserta" })).toBeTruthy();
    expect(await screen.findByText("Hadir 1 · Tidak hadir 0 · Belum dicatat 1 dari 2 peserta.")).toBeTruthy();
    expect(screen.getByText(/Sistem klinik ·/)).toBeTruthy();
    expect(screen.getByText("Lahir 12/04/1990")).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Simpan kehadiran" }).disabled).toBe(true);
    // Memilih status yang sama dengan yang tercatat bukan perubahan.
    fireEvent.click(screen.getByRole("combobox", { name: "Kehadiran Andi Pratama" }));
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "Hadir" }));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Simpan kehadiran" }).disabled).toBe(true);
    fireEvent.click(screen.getByRole("combobox", { name: "Kehadiran Andi Pratama" }));
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "Tidak hadir" }));
    fireEvent.click(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }));
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "Hadir" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (2)" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [
        { participant_ref: REF_A, status: "absent", identity_confirmed: false },
        { participant_ref: REF_B, status: "attended", identity_confirmed: false },
      ]);
    });
    expect(await screen.findByText(/Kehadiran 2 peserta tersimpan/)).toBeTruthy();
  });

  test("negatif: sebelum hari pelaksanaan pilihan nonaktif tanpa tombol simpan; 409 3291 dari server tampil", async () => {
    const belumHadir = daftarKehadiran().items.filter((p) => p.attendance_status !== "attended");
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok(daftarKehadiran({ recordable: false, items: belumHadir, counts: tanpaHadir })) })}
      />,
    );
    expect(await screen.findByText("Belum hari pelaksanaan")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Simpan kehadiran/ })).toBeNull();
    expect(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }).hasAttribute("disabled")).toBe(true);
    expect(galatPesanan(409, amplopGalat(RC.kehadiranSebelumHariLayanan)).pesan).toBe(
      "Kehadiran baru dapat dicatat mulai hari pelaksanaan.",
    );
    expect(galatPesanan(409, amplopGalat(RC.kehadiranBelumTersedia)).pesan).toBe(
      "Kehadiran hanya dapat dicatat untuk pesanan Terjadwal atau Selesai.",
    );
    expect(galatPesanan(403, null).pesan).toBe("Menu ini hanya untuk sub-peran Layanan Pelanggan.");
  });

  // trace: TD-2321 (kursor keyset: peserta yang sudah tampil bisa muncul lagi di halaman berikutnya)
  test("negatif: peserta yang muncul lagi di halaman berikutnya hanya tampil sekali dengan keadaan terbaru", async () => {
    const [andi, bunga] = daftarKehadiran().items;
    if (andi === undefined || bunga === undefined) throw new Error("data uji");
    const citra = { ...bunga, participant_ref: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a33", full_name: "Citra Ayu" };
    const kehadiran = vi.fn((_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? daftarKehadiran({ items: [andi, bunga], next_cursor: "k1", has_more: true })
          : daftarKehadiran({ items: [citra, { ...bunga, attendance_status: "attended", recorded_by: "partner" }] }),
      ),
    );
    const galatKonsol = vi.spyOn(console, "error").mockImplementation(() => undefined);
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran })} />);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    fireEvent.click(within(tabel.closest("section") ?? document.body).getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(within(tabel).getByText("Citra Ayu")).toBeTruthy();
    });
    expect(kehadiran).toHaveBeenLastCalledWith(ID, "k1");
    expect(within(tabel).getAllByText("Bunga Lestari")).toHaveLength(1);
    const namaBaris = within(tabel)
      .getAllByRole("combobox")
      .map((c) => c.getAttribute("aria-label"));
    expect(namaBaris).toEqual(["Kehadiran Andi Pratama", "Kehadiran Citra Ayu", "Kehadiran Bunga Lestari"]);
    expect(galatKonsol.mock.calls.flat().join(" ")).not.toMatch(/same key/);
    galatKonsol.mockRestore();
  });

  test("pesanan belum Terjadwal tidak memuat kehadiran", async () => {
    const kehadiran = vi.fn(() => ok(daftarKehadiran()));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail()), kehadiran })} />);
    await screen.findByRole("button", { name: "Tetapkan jadwal" });
    expect(screen.queryByRole("heading", { name: "Kehadiran peserta" })).toBeNull();
    expect(kehadiran).not.toHaveBeenCalled();
  });

  test("klien memanggil rute kehadiran backoffice dengan badan records", async () => {
    const f = vi.fn<(r: Request) => Promise<Response>>(() => json(200, amplop({ recorded_count: 1, unchanged_count: 0 })));
    const api = buatKlienPesananKorporat("csrf", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await api.catatKehadiran(ID, [{ participant_ref: REF_A, status: "attended", identity_confirmed: true }]);
    expect(h.ok).toBe(true);
    const req = f.mock.calls[0]?.[0];
    expect(req?.method).toBe("POST");
    expect(new URL(req?.url ?? "").pathname).toBe(`/bff/backoffice/v1/corporate-orders/${ID}/attendance`);
    expect(await req?.json()).toEqual({ records: [{ participant_ref: REF_A, status: "attended", identity_confirmed: true }] });
  });
});

describe("ringkasan hasil peserta (US-1914, KEPUTUSAN-2600)", () => {
  const terjadwal = () => detail({ status: "scheduled" });
  /** Kedua peserta tercatat Hadir (KEPUTUSAN-2813: hanya peserta Hadir yang dapat diberi kesimpulan). */
  const semuaHadir = (): DaftarKehadiran => {
    const d = daftarKehadiran();
    return { ...d, counts: { total: 2, attended: 2, absent: 0, not_recorded: 0 }, items: d.items.map((p) => ({ ...p, attendance_status: "attended" as const })) };
  };
  const kehadiranHadir = () => ok(semuaHadir());

  const pilihKesimpulan = (nama: string, opsi: string): void => {
    fireEvent.click(screen.getByRole("combobox", { name: `Kesimpulan ${nama}` }));
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: opsi }));
  };

  // trace: US-1914 AC4, KEPUTUSAN-2600 (Back Office hanya menulis; konfirmasi sebelum simpan; label netral)
  test("Layanan Pelanggan memilih kesimpulan, meninjau, lalu menyimpan; kesimpulan tidak dibaca atau ditampilkan", async () => {
    const catatRingkasan = vi.fn(() => ok({ recorded_count: 2 }));
    const { container } = render(
      <DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran: kehadiranHadir, catatRingkasan })} />,
    );
    expect(await screen.findByRole("heading", { name: "Ringkasan hasil peserta" })).toBeTruthy();
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    periksaTabelRingkas(tabel, { tetap: ["Peserta", "Kesimpulan"], sembunyi: ["Nomor induk karyawan"], label: ["NIK"] });
    expect(screen.getByText(/Kesimpulan yang sudah tercatat tidak ditampilkan di sini/)).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Tinjau ringkasan" }).disabled).toBe(true);
    // Tiga label netral sesuai KEPUTUSAN-1789.
    fireEvent.click(screen.getByRole("combobox", { name: "Kesimpulan Andi Pratama" }));
    expect(within(screen.getByRole("listbox")).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Belum dipilih",
      "Fit",
      "Fit dengan catatan",
      "Tidak fit sementara",
    ]);
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "Fit dengan catatan" }));
    pilihKesimpulan("Bunga Lestari", "Tidak fit sementara");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (2)" }));
    // Konfirmasi: belum ada permintaan sampai "Catat ringkasan".
    expect(catatRingkasan).not.toHaveBeenCalled();
    const konfirmasi = screen.getByRole("group", { name: "Catat ringkasan hasil ini?" });
    expect(within(konfirmasi).getByText(/Kesimpulan untuk 2 peserta: Fit dengan catatan 1 · Tidak fit sementara 1/)).toBeTruthy();
    expect(within(konfirmasi).getByText("Andi Pratama: Fit dengan catatan")).toBeTruthy();
    expect(within(konfirmasi).getByText("Bunga Lestari: Tidak fit sementara")).toBeTruthy();
    fireEvent.click(within(konfirmasi).getByRole("button", { name: "Catat ringkasan" }));
    await waitFor(() => {
      expect(catatRingkasan).toHaveBeenCalledWith(ID, [
        { participant_ref: REF_A, conclusion: "fit_with_notes" },
        { participant_ref: REF_B, conclusion: "temporarily_unfit" },
      ]);
    });
    expect(await screen.findByText(/Ringkasan 2 peserta tersimpan/)).toBeTruthy();
    // AC4: tidak ada kesimpulan yang tampil sesudah simpan; pilihan kembali kosong.
    expect(screen.queryByText("Andi Pratama: Fit dengan catatan")).toBeNull();
    expect(screen.getByRole("combobox", { name: "Kesimpulan Andi Pratama" }).textContent).toContain("Belum dipilih");
  });

  test("batal di panel konfirmasi tidak mengirim apa pun", async () => {
    const catatRingkasan = vi.fn(() => ok({ recorded_count: 1 }));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), catatRingkasan })} />);
    await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    pilihKesimpulan("Andi Pratama", "Fit");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (1)" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Catat ringkasan hasil ini?" })).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("group", { name: "Catat ringkasan hasil ini?" })).toBeNull();
    expect(catatRingkasan).not.toHaveBeenCalled();
  });

  test("negatif: sebelum hari pelaksanaan tanpa peserta Hadir tidak ada pilihan dan tombol tinjau", async () => {
    const belumHadir = daftarKehadiran().items.filter((p) => p.attendance_status !== "attended");
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok(daftarKehadiran({ recordable: false, items: belumHadir, counts: tanpaHadir })) })}
      />,
    );
    expect(await screen.findByText("Ringkasan hasil dapat dicatat mulai hari pelaksanaan pesanan.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Tinjau ringkasan/ })).toBeNull();
    expect(screen.queryByRole("combobox", { name: /^Kesimpulan / })).toBeNull();
  });

  // trace: KEPUTUSAN-4032 (jadwal diundur sesudah sebagian peserta hadir: peserta Hadir langsung diproses)
  test("jadwal diundur: peserta yang sudah Hadir tetap dapat dikoreksi kehadirannya dan diberi kesimpulan", async () => {
    const catatRingkasan = vi.fn(() => ok({ recorded_count: 1 }));
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok(daftarKehadiran({ recordable: false })), catatRingkasan })}
      />,
    );
    expect(await screen.findByText(/Peserta yang sudah tercatat Hadir tetap dapat dikoreksi/)).toBeTruthy();
    expect(screen.getByRole("combobox", { name: "Kehadiran Andi Pratama" }).hasAttribute("disabled")).toBe(false);
    expect(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }).hasAttribute("disabled")).toBe(true);
    expect(screen.getByRole("button", { name: /^Simpan kehadiran/ })).toBeTruthy();
    expect(screen.queryByText("Ringkasan hasil dapat dicatat mulai hari pelaksanaan pesanan.")).toBeNull();
    pilihKesimpulan("Andi Pratama", "Fit");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (1)" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Catat ringkasan hasil ini?" })).getByRole("button", { name: "Catat ringkasan" }));
    await waitFor(() => {
      expect(catatRingkasan).toHaveBeenCalledTimes(1);
    });
  });

  test("negatif: galat 3292, 3293, dan 3005 dari server tampil dengan teks sendiri; pilihan tetap", async () => {
    for (const [kode, teks] of [
      [RC.ringkasanHasilBelumTersedia, "Ringkasan hasil hanya dapat dicatat untuk pesanan Terjadwal atau Selesai."],
      [RC.ringkasanHasilSebelumHariLayanan, "Ringkasan hasil baru dapat dicatat mulai hari pelaksanaan."],
      [RC.konflikStatus, "Ringkasan sedang dicatat bersamaan oleh pengguna lain. Tunggu sebentar, lalu simpan lagi."],
    ] as const) {
      const catatRingkasan = vi.fn(() => Promise.resolve(galatPesanan(409, amplopGalat(kode), false, true)));
      render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran: kehadiranHadir, catatRingkasan })} />);
      await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
      pilihKesimpulan("Bunga Lestari", "Fit");
      fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (1)" }));
      fireEvent.click(screen.getByRole("button", { name: "Catat ringkasan" }));
      expect(await screen.findByText(teks)).toBeTruthy();
      expect(screen.queryByText(/Ringkasan .* peserta tersimpan/)).toBeNull();
      // Pilihan tidak hilang: dapat dicoba lagi.
      expect(screen.getByRole("button", { name: "Tinjau ringkasan (1)" })).toBeTruthy();
      cleanup();
    }
  });

  test("negatif: 3005 pada ringkasan berbeda dari 3005 pada jadwal; 403 dan 422 punya teks", () => {
    expect(galatPesanan(409, amplopGalat(RC.konflikStatus), false, true).pesan).toMatch(/dicatat bersamaan/);
    expect(galatPesanan(409, amplopGalat(RC.konflikStatus)).pesan).toMatch(/sudah tidak dapat dijadwalkan/);
    expect(galatPesanan(403, null, false, true).pesan).toBe("Menu ini hanya untuk sub-peran Layanan Pelanggan.");
    expect(galatPesanan(422, null, false, true).pesan).toMatch(/Isian tidak valid/);
  });

  test("negatif: sub-peran lain (daftar peserta 403) tidak melihat aksi pencatatan", async () => {
    const kehadiran = vi.fn(() => Promise.resolve(galatPesanan(403, null)));
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran })} />);
    expect(await screen.findByText("Peserta untuk ringkasan hasil gagal dimuat")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Tinjau ringkasan/ })).toBeNull();
    expect(screen.queryByRole("combobox", { name: /Kesimpulan/ })).toBeNull();
  });

  test("pesanan belum Terjadwal tidak menampilkan panel ringkasan", async () => {
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(detail()) })} />);
    await screen.findByText("Riwayat status");
    expect(screen.queryByRole("heading", { name: "Ringkasan hasil peserta" })).toBeNull();
  });

  test("lebih dari 50 peserta dikirim berkelompok; kelompok yang sudah tersimpan tidak dikirim ulang saat kelompok berikutnya gagal", async () => {
    const banyak = Array.from({ length: 51 }, (_, i) => ({
      participant_ref: `0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f${String(1000 + i)}`,
      full_name: `Peserta ${String(1000 + i)}`,
      birth_date: "1990-01-01",
      employee_number: null,
      attendance_status: "attended" as const,
      recorded_by: "backoffice" as const,
      identity_confirmed: false,
      recorded_at: "2027-01-20T02:15:00Z",
    }));
    const catatRingkasan = vi
      .fn<KlienPesananKorporat["catatRingkasan"]>()
      .mockResolvedValueOnce({ ok: true, data: { recorded_count: 50 } })
      .mockResolvedValueOnce(galatPesanan(409, amplopGalat(RC.konflikStatus), false, true));
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({
          detail: () => ok(terjadwal()),
          kehadiran: () => ok(daftarKehadiran({ items: banyak, counts: { total: 51, attended: 51, absent: 0, not_recorded: 0 } })),
          catatRingkasan,
        })}
      />,
    );
    await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    for (const p of banyak) pilihKesimpulan(p.full_name, "Fit");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (51)" }));
    fireEvent.click(screen.getByRole("button", { name: "Catat ringkasan" }));
    expect(await screen.findByText(/Ringkasan sedang dicatat bersamaan/)).toBeTruthy();
    expect(catatRingkasan.mock.calls[0]?.[1]).toHaveLength(50);
    expect(catatRingkasan.mock.calls[1]?.[1]).toHaveLength(1);
    expect(screen.getByText("50 peserta pertama sudah tersimpan; sisanya belum.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Tinjau ringkasan (1)" })).toBeTruthy();
  });

  // trace: KEPUTUSAN-2813, TD-1522 (hanya peserta Hadir yang ditawarkan)
  test("negatif: peserta Tidak hadir dan belum dicatat tidak mendapat pilihan kesimpulan; sebabnya tertulis", async () => {
    const absen = {
      participant_ref: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a33",
      full_name: "Citra Absen",
      birth_date: "1991-02-03",
      employee_number: null,
      attendance_status: "absent" as const,
      recorded_by: "backoffice" as const,
      identity_confirmed: false,
      recorded_at: "2027-01-20T02:15:00Z",
    };
    const d = daftarKehadiran();
    const catatRingkasan = vi.fn(() => ok({ recorded_count: 1 }));
    const { container } = render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok({ ...d, items: [...d.items, absen] }), catatRingkasan })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(screen.getByText(/Kesimpulan hanya dapat dicatat untuk peserta yang tercatat Hadir/)).toBeTruthy();
    expect(screen.getByRole("combobox", { name: "Kesimpulan Andi Pratama" })).toBeTruthy();
    expect(screen.queryByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Kesimpulan Citra Absen" })).toBeNull();
    const baris = (nama: string) => within(tabel).getByRole("row", { name: new RegExp(nama) });
    expect(sel(baris("Bunga Lestari"), "Kesimpulan").textContent).toBe("Kehadiran belum dicatat: kesimpulan tidak dapat dicatat");
    expect(sel(baris("Citra Absen"), "Kesimpulan").textContent).toBe("Tidak hadir: kesimpulan tidak dapat dicatat");
    expect(await pelanggaranA11y(container)).toEqual([]);
    pilihKesimpulan("Andi Pratama", "Fit");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Catat ringkasan" }));
    await waitFor(() => {
      expect(catatRingkasan).toHaveBeenCalledWith(ID, [{ participant_ref: REF_A, conclusion: "fit" }]);
    });
  });

  // trace: TD-2321, TD-2420 (kursor keyset: peserta yang sudah tampil bisa muncul lagi di halaman berikutnya)
  test("negatif: peserta yang muncul lagi di halaman berikutnya hanya tampil sekali dengan keadaan terbaru", async () => {
    const [andi, bunga] = daftarKehadiran().items;
    if (andi === undefined || bunga === undefined) throw new Error("data uji");
    const citra = { ...andi, participant_ref: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a33", full_name: "Citra Ayu", employee_number: "EMP-003" };
    // Kehadiran Bunga dicatat sesudah halaman pertama dimuat: halaman berikutnya memuatnya lagi sebagai Hadir.
    const bungaHadir = { ...bunga, attendance_status: "attended" as const, recorded_by: "partner" as const, recorded_at: "2027-01-20T03:00:00Z" };
    const kehadiran = vi.fn((_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? daftarKehadiran({ items: [andi, bunga], next_cursor: "k1", has_more: true })
          : daftarKehadiran({ items: [citra, bungaHadir] }),
      ),
    );
    const catatRingkasan = vi.fn(() => ok({ recorded_count: 1 }));
    const galatKonsol = vi.spyOn(console, "error").mockImplementation(() => undefined);
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran, catatRingkasan })} />);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(within(tabel).queryByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toBeNull();
    fireEvent.click(within(tabel.closest("section") ?? document.body).getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(within(tabel).getByText("Citra Ayu")).toBeTruthy();
    });
    expect(kehadiran).toHaveBeenLastCalledWith(ID, "k1");
    expect(within(tabel).getAllByText("Bunga Lestari")).toHaveLength(1);
    const namaBaris = within(tabel)
      .getAllByRole("rowheader")
      .map((r) => r.firstChild?.textContent);
    expect(namaBaris).toEqual(["Andi Pratama", "Citra Ayu", "Bunga Lestari"]);
    // Keadaan terbaru dipakai: Bunga kini Hadir sehingga dapat diberi kesimpulan, sekali saja.
    expect(within(tabel).getAllByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toHaveLength(1);
    expect(within(tabel).queryByText(/Kehadiran belum dicatat/)).toBeNull();
    pilihKesimpulan("Bunga Lestari", "Fit");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Catat ringkasan" }));
    await waitFor(() => {
      expect(catatRingkasan).toHaveBeenCalledWith(ID, [{ participant_ref: REF_B, conclusion: "fit" }]);
    });
    expect(galatKonsol.mock.calls.flat().join(" ")).not.toMatch(/same key/);
    galatKonsol.mockRestore();
  });

  // trace: TD-2897 (penilaian "ada peserta Hadir" dari hitungan server, bukan halaman yang sudah dimuat)
  test("peserta Hadir hanya di halaman berikutnya: bukan 'belum dapat dicatat'; petunjuk muat lagi lalu dapat dipilih", async () => {
    const [andi, bunga] = daftarKehadiran().items;
    if (andi === undefined || bunga === undefined) throw new Error("data uji");
    const kehadiran = (_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? daftarKehadiran({ recordable: false, items: [bunga], next_cursor: "k1", has_more: true })
          : daftarKehadiran({ recordable: false, items: [andi] }),
      );
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran })} />);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    const panel = within(tabel.closest("section") ?? document.body);
    expect(panel.queryByText("Ringkasan belum dapat dicatat")).toBeNull();
    expect(panel.getByText("Peserta Hadir ada di halaman berikutnya")).toBeTruthy();
    expect(panel.getByRole<HTMLButtonElement>("button", { name: "Tinjau ringkasan" }).disabled).toBe(true);
    fireEvent.click(panel.getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(panel.getByRole("combobox", { name: "Kesimpulan Andi Pratama" })).toBeTruthy();
    });
    expect(panel.queryByText("Peserta Hadir ada di halaman berikutnya")).toBeNull();
  });

  test("hitungan Hadir diperbarui saat memuat halaman berikutnya (Hadir dicatat di tempat lain sesudah halaman pertama)", async () => {
    const [andi, bunga] = daftarKehadiran().items;
    if (andi === undefined || bunga === undefined) throw new Error("data uji");
    const belumBunga = { ...bunga, attendance_status: "not_recorded" as const, recorded_by: null, recorded_at: null };
    const kehadiran = (_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? { ...daftarKehadiran({ items: [belumBunga], next_cursor: "k1", has_more: true }), counts: tanpaHadir }
          : daftarKehadiran({ items: [andi] }),
      );
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran })} />);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    const panel = within(tabel.closest("section") ?? document.body);
    expect(panel.getByText("Belum ada peserta yang tercatat Hadir")).toBeTruthy();
    fireEvent.click(panel.getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(panel.getByRole("combobox", { name: "Kesimpulan Andi Pratama" })).toBeTruthy();
    });
    expect(panel.queryByText("Belum ada peserta yang tercatat Hadir")).toBeNull();
    expect(panel.getByRole("button", { name: /Tinjau ringkasan/ })).toBeTruthy();
  });

  test("negatif: tanpa peserta Hadir di seluruh pesanan, petunjuk mencatat kehadiran tampil meski daftar masih berhalaman", async () => {
    const d = daftarKehadiran();
    const belum = d.items.filter((p) => p.attendance_status !== "attended");
    render(
      <DetailPesananKorporat
        csrfToken="c"
        pesananId={ID}
        klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok({ ...d, counts: tanpaHadir, items: belum, next_cursor: "k1", has_more: true }) })}
      />,
    );
    expect(await screen.findByText("Belum ada peserta yang tercatat Hadir")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Tinjau ringkasan/ })).toBeNull();
  });

  test("negatif: tanpa peserta Hadir tampil petunjuk mencatat kehadiran, tanpa tombol tinjau", async () => {
    const d = daftarKehadiran();
    const belum = { ...d, counts: tanpaHadir, items: d.items.map((p) => ({ ...p, attendance_status: "not_recorded" as const, recorded_by: null, recorded_at: null })) };
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran: () => ok(belum) })} />);
    expect(await screen.findByText("Belum ada peserta yang tercatat Hadir")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Tinjau ringkasan/ })).toBeNull();
    expect(screen.queryByRole("combobox", { name: /^Kesimpulan / })).toBeNull();
  });

  // trace: KEPUTUSAN-2813 (server menolak seluruh permintaan bila kehadiran berubah sesudah daftar dimuat)
  test("negatif: 422 not_attended menyebut nama peserta, memuat ulang daftar, dan membuang pilihan yang tidak lagi sah", async () => {
    // Kehadiran Bunga dikoreksi di tempat lain sesudah daftar dimuat: sebelum simpan Hadir, sesudahnya belum dicatat.
    let dikoreksi = false;
    const kehadiran = vi.fn(() => ok(dikoreksi ? daftarKehadiran() : semuaHadir()));
    const galat = galatPesanan(
      422,
      {
        metadata: { errors: [{ field: "records[1].participant_ref", code: "not_attended", message: "Peserta tidak tercatat Hadir" }] },
      },
      false,
      true,
    );
    expect(galat.kodeIsian).toEqual({ "records[1].participant_ref": "not_attended" });
    const catatRingkasan = vi.fn(() => {
      dikoreksi = true;
      return Promise.resolve(galat);
    });
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran, catatRingkasan })} />);
    await screen.findByRole("combobox", { name: "Kesimpulan Bunga Lestari" });
    pilihKesimpulan("Andi Pratama", "Fit");
    pilihKesimpulan("Bunga Lestari", "Fit dengan catatan");
    fireEvent.click(screen.getByRole("button", { name: "Tinjau ringkasan (2)" }));
    fireEvent.click(screen.getByRole("button", { name: "Catat ringkasan" }));
    expect(await screen.findByText(/Peserta berikut tidak lagi tercatat Hadir, jadi kesimpulannya tidak dapat dicatat: Bunga Lestari\./)).toBeTruthy();
    expect(screen.queryByText(/Ringkasan .* peserta tersimpan/)).toBeNull();
    // Daftar dimuat ulang: Bunga tidak lagi dapat dipilih; pilihan Andi tetap.
    await waitFor(() => {
      expect(screen.queryByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toBeNull();
    });
    expect(screen.getByRole("button", { name: "Tinjau ringkasan (1)" })).toBeTruthy();
  });

  test("kehadiran yang baru disimpan memuat ulang panel ringkasan sehingga peserta yang kini Hadir dapat dipilih", async () => {
    let tersimpan = false;
    const kehadiran = vi.fn(() => ok(tersimpan ? semuaHadir() : daftarKehadiran()));
    const catatKehadiran = vi.fn(() => {
      tersimpan = true;
      return ok({ recorded_count: 1, unchanged_count: 0 });
    });
    render(<DetailPesananKorporat csrfToken="c" pesananId={ID} klien={klien({ detail: () => ok(terjadwal()), kehadiran, catatKehadiran })} />);
    await screen.findByRole("combobox", { name: "Kesimpulan Andi Pratama" });
    expect(screen.queryByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toBeNull();
    fireEvent.click(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }));
    fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "Hadir" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    expect(await screen.findByRole("combobox", { name: "Kesimpulan Bunga Lestari" })).toBeTruthy();
  });

  test("klien memanggil rute ringkasan backoffice dengan badan records dan tanpa membaca kesimpulan", async () => {
    const f = vi.fn<(r: Request) => Promise<Response>>(() => json(200, amplop({ recorded_count: 1 })));
    const api = buatKlienPesananKorporat("csrf", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await api.catatRingkasan(ID, [{ participant_ref: REF_A, conclusion: "fit" }]);
    expect(h).toEqual({ ok: true, data: { recorded_count: 1 } });
    const req = f.mock.calls[0]?.[0];
    expect(req?.method).toBe("POST");
    expect(new URL(req?.url ?? "").pathname).toBe(`/bff/backoffice/v1/corporate-orders/${ID}/result-summaries`);
    expect(await req?.json()).toEqual({ records: [{ participant_ref: REF_A, conclusion: "fit" }] });
  });
});
