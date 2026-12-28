import { RC } from "@rs/api-client";
import type React from "react";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import {
  buatKlienPesanan,
  type DetailPesanan as Detail,
  type HalamanApi,
  type BerkasKehadiran,
  type JumlahStatusPesanan,
  type KlienPesanan,
  type RekapKehadiran,
  type RingkasanPesanan,
} from "../../lib/pesanan/klien.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import {
  LABEL_STATUS_PESANAN,
  formatJadwal,
  formatJadwalPendek,
  formatTanggal,
  labelLokasi,
  labelStatusInvoice,
  labelStatusKehadiran,
  labelStatusPesanan,
  pelaksanaan,
  ruteKehadiranPesanan,
  rutePesanan,
  tabStatusPesanan,
} from "../../lib/pesanan/model.ts";
import { DaftarPesanan } from "./DaftarPesanan.tsx";
import { DetailPesanan } from "./DetailPesanan.tsx";
import { KehadiranPesanan } from "./KehadiranPesanan.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

/** Pola `beranda/a11y.test.tsx`: axe WCAG 2.x A/AA; kontras diperiksa `pnpm kontras` (jsdom tanpa gaya). */
async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

/** Komponen halaman dirender di dalam `<main>` kerangka (KerangkaKorporat). */
const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

/** Teks sel seperti terlihat di layar lebar: isi khusus ponsel (TD-853, `kp-pesanan-ponsel`, `kp-ponsel-saja`) dibuang. */
const teksLebar = (sel: HTMLElement): string => {
  const salinan = sel.cloneNode(true) as HTMLElement;
  for (const e of salinan.querySelectorAll(".kp-pesanan-ponsel, .kp-ponsel-saja")) e.remove();
  return salinan.textContent;
};

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

const ringkasan = (o: Partial<RingkasanPesanan> = {}): RingkasanPesanan => ({
  corporate_order_id: ID,
  created_at: "2026-12-01T03:00:00Z",
  status: "awaiting_payment",
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  participant_count: 25,
  ...o,
});

const PAKET = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

const detail = (o: Partial<Detail> = {}): Detail => ({
  ...ringkasan(),
  catalog_item_id: PAKET,
  onsite_address: null,
  status_history: [{ status: "awaiting_payment", changed_at: "2026-12-01T03:00:00Z" }],
  schedule_changes: [],
  ...o,
});

const halaman = (items: readonly RingkasanPesanan[], nextCursor: string | null = null): HalamanApi<RingkasanPesanan> => ({
  items,
  hasMore: nextCursor !== null,
  nextCursor,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienPesanan>): KlienPesanan => ({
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

describe("model pesanan", () => {
  test("nama status persis UP-80 dengan nada KR-25; status tak dikenal tampil netral, tidak ditebak", () => {
    expect(Object.values(LABEL_STATUS_PESANAN).map((s) => `${s.label}=${s.tone}`)).toEqual([
      "Menunggu pembayaran=warning",
      "Lunas, menunggu jadwal=info",
      "Terjadwal=info",
      "Selesai=success",
      "Dibatalkan=neutral",
      "Ditutup manual=neutral",
    ]);
    expect(labelStatusPesanan("closed_manually")).toEqual({ label: "Ditutup manual", tone: "neutral" });
    expect(labelStatusPesanan("overdue")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(labelStatusPesanan("toString")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(labelLokasi("onsite")).toBe("On-site (di kantor perusahaan)");
    expect(labelLokasi("partner_site")).toBe("Di rekanan");
    expect(labelLokasi("online")).toBe("-");
  });
  // trace: US-1911 AC1, AB-40 (jam di zona lokasi, misalnya "10.00 WITA")
  test("jadwal tampil di zona lokasi dengan singkatan WIB/WITA/WIT; zona tak dikenal tidak ditebak", () => {
    expect(formatJadwal("2027-01-11T02:00:00Z", "Asia/Makassar")).toEqual({ tanggal: "Senin, 11 Januari 2027", jam: "10.00 WITA" });
    expect(formatJadwal("2027-01-11T02:00:00Z", "Asia/Jakarta")?.jam).toBe("09.00 WIB");
    expect(formatJadwal("2027-01-11T02:00:00Z", "Asia/Jayapura")?.jam).toBe("11.00 WIT");
    expect(formatJadwal("2027-01-11T02:00:00Z", "Asia/Singapore")?.jam).toBe("10.00 Asia/Singapore");
    expect(formatJadwal("bukan-waktu", "Asia/Makassar")).toBeNull();
    expect(formatJadwal("2027-01-11T02:00:00Z", "Zona/Rusak")).toBeNull();
  });
  // trace: TD-351 (kolom Pelaksanaan), TD-572 (jadwal terdekat), AB-40
  test("jadwal pendek di zona lokasi; pelaksanaan per status; zona atau waktu rusak tidak ditebak", () => {
    expect(formatJadwalPendek("2027-01-11T02:00:00Z", "Asia/Makassar")).toEqual({
      hari: "Sen",
      tanggalAngka: "11",
      bulan: "Jan",
      tanggalPenuh: "Sen, 11 Jan 2027",
      jam: "10.00 WITA",
      tanggalKalender: "2027-01-11",
    });
    // 23.30 WIB Minggu masih Minggu di Jakarta, sudah Senin di Jayapura.
    expect(formatJadwalPendek("2027-01-10T16:30:00Z", "Asia/Jakarta")?.tanggalPenuh).toBe("Min, 10 Jan 2027");
    expect(formatJadwalPendek("2027-01-10T16:30:00Z", "Asia/Jayapura")?.tanggalPenuh).toBe("Sen, 11 Jan 2027");
    expect(formatJadwalPendek("2027-01-10T16:30:00Z", "Asia/Jayapura")?.jam).toBe("01.30 WIT");
    expect(formatJadwalPendek("bukan-waktu", "Asia/Makassar")).toBeNull();
    expect(formatJadwalPendek("2027-01-11T02:00:00Z", "Zona/Rusak")).toBeNull();
    const jadwal = (status: string) => pelaksanaan(status, "2027-01-11T02:00:00Z", "Asia/Makassar");
    expect(jadwal("scheduled")).toMatchObject({ jenis: "jadwal", jadwal: { tanggalPenuh: "Sen, 11 Jan 2027" } });
    expect(jadwal("completed").jenis).toBe("jadwal");
    expect(jadwal("closed_manually")).toEqual({ jenis: "teks", teks: "Tidak dilaksanakan" });
    expect(jadwal("cancelled")).toEqual({ jenis: "teks", teks: "Tidak dilaksanakan" });
    expect(pelaksanaan("awaiting_payment", null, null)).toEqual({ jenis: "teks", teks: "Menunggu jadwal" });
    expect(pelaksanaan("paid_awaiting_schedule", undefined, undefined)).toEqual({ jenis: "teks", teks: "Menunggu jadwal" });
    expect(pelaksanaan("scheduled", null, null)).toEqual({ jenis: "teks", teks: "-" });
    expect(pelaksanaan("scheduled", "2027-01-11T02:00:00Z", "Zona/Rusak")).toEqual({ jenis: "teks", teks: "-" });
    expect(pelaksanaan("status_baru", "2027-01-11T02:00:00Z", "Asia/Makassar")).toEqual({ jenis: "teks", teks: "-" });
  });
  test("negatif: rute detail meng-encode ID sehingga tidak membentuk jalur lain", () => {
    expect(rutePesanan(ID)).toBe(`/pesanan/${ID}`);
    expect(rutePesanan("../kelola-hr")).toBe("/pesanan/..%2Fkelola-hr");
  });
});

describe("klien pesanan", () => {
  test("daftar memanggil GET /v1/corporate/orders lewat BFF dengan limit dan cursor; detail memanggil path pesanan", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? ""}`);
      if (u.pathname.endsWith("/orders")) return json(200, amplopDaftar([ringkasan()], { has_more: true, next_cursor: "k2" }));
      return json(200, amplop(detail()));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar();
    expect(h.ok && h.data).toEqual({ items: [ringkasan()], hasMore: true, nextCursor: "k2" });
    await k.daftar("k2");
    const d = await k.detail(ID);
    expect(d.ok && d.data.status_history).toHaveLength(1);
    expect(dipanggil).toEqual([
      "GET /bff/v1/corporate/orders?limit=20 csrf=c",
      "GET /bff/v1/corporate/orders?limit=20&cursor=k2 csrf=c",
      `GET /bff/v1/corporate/orders/${ID} csrf=c`,
    ]);
  });
  test("404, 403, dan galat jaringan menjadi galat terkendali", async () => {
    const opsi = (f: () => Promise<Response>) => ({ fetch: f, basis: "http://bff.invalid/bff" });
    expect(await buatKlienPesanan("c", opsi(() => json(404, amplopGalat(RC.tidakDitemukan)))).detail(ID)).toMatchObject({ ok: false, status: 404, kode: RC.tidakDitemukan });
    expect(await buatKlienPesanan("c", opsi(() => json(403, amplopGalat(RC.tidakDiizinkan)))).daftar()).toMatchObject({ ok: false, status: 403 });
    expect(await buatKlienPesanan("c", opsi(() => Promise.reject(new Error("x")))).daftar()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("DaftarPesanan", () => {
  // trace: TD-573 (kolom nomor pesanan PK-YYMMDD-XXXXXX menaut ke detail; pesanan lama tanpa nomor tampil "-")
  test("menampilkan nomor, paket, rekanan, lokasi, jumlah peserta, dan status bersimbol; nomor menaut ke detail; tanpa harga", async () => {
    render(
      <DaftarPesanan
        csrfToken="c"
        klien={klien({
          daftar: () =>
            ok(
              halaman([
                ringkasan({ order_number: "PK-261201-7K3QXP" }),
                ringkasan({
                  corporate_order_id: "b",
                  order_number: "PK-261130-ZZ09AB",
                  status: "scheduled",
                  location_kind: "onsite",
                  service_name: "Vaksin influenza",
                  participant_count: 40,
                  schedule_starts_at: "2027-01-11T02:00:00Z",
                  schedule_time_zone: "Asia/Makassar",
                }),
                ringkasan({ corporate_order_id: "c", status: "cancelled", service_name: "Pemeriksaan lab", participant_count: 10 }),
              ]),
            ),
        })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: "Pesanan perusahaan Anda, terbaru di atas" });
    // Paket dan rekanan satu sel dua baris (mockup yang disetujui user 2026-12-07, audit desain korporat #8).
    expect(within(tabel).getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "Nomor pesanan",
      "Layanan dan rekanan",
      "Pelaksanaan",
      "Lokasi",
      "Jumlah peserta",
      "Status pesanan",
      "Buka detail",
    ]);
    const baris = within(tabel).getAllByRole("row").slice(1);
    // Pelaksanaan (TD-351): jadwal berlaku di zona lokasi (AB-40); belum dijadwalkan = "Menunggu jadwal". Isi khusus ponsel
    // (TD-853, disembunyikan CSS di layar lebar; jsdom tanpa CSS) dikeluarkan di sini dan diuji tersendiri.
    expect(baris.map((b) => within(b).getAllByRole("cell").map(teksLebar))).toEqual([
      ["PK-261201-7K3QXP", "Paket MCU dasarKlinik Sehat Sentosa", "Menunggu jadwal", "Di rekanan", "25 orang", "!Menunggu pembayaran", ""],
      ["PK-261130-ZZ09AB", "Vaksin influenzaKlinik Sehat Sentosa", "Sen, 11 Jan 202710.00 WITA", "On-site (di kantor perusahaan)", "40 orang", "●Terjadwal", ""],
      ["-", "Pemeriksaan labKlinik Sehat Sentosa", "Tidak dilaksanakan", "Di rekanan", "10 orang", "○Dibatalkan", ""],
    ]);
    // Seluruh baris dapat diklik ke detail (permintaan user 2026-12-07 02:06 UTC); tautan nama paket tetap jalur keyboard.
    for (const b of baris) expect(b.className).toContain("rs-dt__baris-klik");
    // Satu tautan baris per baris: di nomor bila ada (mockup pesanan), di nama layanan untuk pesanan tanpa nomor.
    const tautanLebar = within(tabel)
      .getAllByRole("link")
      .filter((a) => !a.classList.contains("kp-ponsel-saja"));
    expect(tautanLebar.map((a) => a.textContent)).toEqual(["PK-261201-7K3QXP", "PK-261130-ZZ09AB", "Pemeriksaan lab"]);
    for (const a of tautanLebar) expect(a.hasAttribute("data-row-link")).toBe(true);
    expect(within(tabel).getByRole("link", { name: "Paket MCU dasar" }).className).toContain("kp-ponsel-saja");
    expect(within(tabel).getAllByText("Klinik Sehat Sentosa").map((e) => e.className)).toEqual(["rs-dt__sub", "rs-dt__sub", "rs-dt__sub"]);
    expect(within(tabel).getByRole("columnheader", { name: "Jumlah peserta" }).classList.contains("rs-dt__num")).toBe(true);
    expect(within(tabel).getByRole("link", { name: "PK-261201-7K3QXP" }).getAttribute("href")).toBe(`/pesanan/${ID}`);
    expect(within(tabel).getByRole("link", { name: "Pemeriksaan lab" }).getAttribute("href")).toBe("/pesanan/c");
    // Tanpa harga di layar lebar maupun ponsel (teks per elemen, supaya sambungan "dasar" + "Paket" bukan "rP").
    for (const e of document.body.querySelectorAll("td, th")) expect(e.textContent).not.toMatch(/Rp\s?\d|margin|harga/i);
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });
  // trace: TD-853 (ponsel: status terlihat tanpa gulir samping; pola dua baris Beranda KEPUTUSAN-1882)
  test("ponsel: kolom lebar bertanda; nomor, pelaksanaan, status, peserta, dan lokasi di bawah nama layanan; satu tautan ponsel per baris bernomor", async () => {
    render(
      <DaftarPesanan
        csrfToken="c"
        klien={klien({
          daftar: () =>
            ok(
              halaman([
                ringkasan({ order_number: "PK-261201-7K3QXP" }),
                ringkasan({ corporate_order_id: "c", status: "cancelled", service_name: "Pemeriksaan lab", participant_count: 10, location_kind: "onsite" }),
              ]),
            ),
        })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: "Pesanan perusahaan Anda, terbaru di atas" });
    expect(tabel.className).toContain("kp-daftar-pesanan");
    // Hanya kolom "Layanan dan rekanan" dan panah yang tetap di ponsel.
    expect(
      within(tabel)
        .getAllByRole("columnheader")
        .filter((h) => !h.classList.contains("kp-kol-lebar"))
        .map((h) => h.textContent),
    ).toEqual(["Layanan dan rekanan", "Buka detail"]);
    const semua = within(tabel).getAllByRole("row");
    const b1 = semua[1];
    const b2 = semua[2];
    if (b1 === undefined || b2 === undefined) throw new Error("dua baris pesanan");
    expect(within(b1).getAllByRole("cell").filter((c) => !c.classList.contains("kp-kol-lebar"))).toHaveLength(2);
    const ponsel1 = b1.querySelector(".kp-pesanan-ponsel");
    expect(ponsel1?.textContent).toBe("PK-261201-7K3QXPMenunggu jadwal!Menunggu pembayaran25 orang · Di rekanan");
    expect(b2.querySelector(".kp-pesanan-ponsel")?.textContent).toBe("Tidak dilaksanakan○Dibatalkan10 orang · On-site (di kantor perusahaan)");
    // Baris bernomor: tautan ponsel di nama layanan ke detail yang sama, bukan tautan baris kedua.
    const ponsel = within(b1).getByRole("link", { name: "Paket MCU dasar" });
    expect(ponsel.className).toContain("kp-ponsel-saja");
    expect(ponsel.getAttribute("href")).toBe(`/pesanan/${ID}`);
    expect(ponsel.hasAttribute("data-row-link")).toBe(false);
    expect(b1.querySelector(".kp-lebar-saja")?.textContent).toBe("Paket MCU dasar");
    // Baris tanpa nomor: tautan nama layanan dipakai di semua lebar, tanpa salinan.
    expect(within(b2).getAllByRole("link").map((a) => a.textContent)).toEqual(["Pemeriksaan lab"]);
  });
  test("kosong: 'Belum ada pesanan' dengan tautan 'Lihat katalog'", async () => {
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />);
    expect(await screen.findByRole("heading", { level: 2, name: "Belum ada pesanan" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "Lihat katalog" }).getAttribute("href")).toBe("/katalog");
    expect(screen.queryByRole("table")).toBeNull();
  });
  test("tombol 'Buat pesanan' membuka wizard (CR-051 U-8a), tampil saat daftar berisi maupun kosong", async () => {
    const isi = render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([ringkasan()])) })} />);
    await screen.findByRole("table");
    expect(screen.getByRole("link", { name: "Buat pesanan" }).getAttribute("href")).toBe("/pesanan/baru");
    isi.unmount();
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />);
    await screen.findByRole("heading", { level: 2, name: "Belum ada pesanan" });
    expect(screen.getByRole("link", { name: "Buat pesanan" }).getAttribute("href")).toBe("/pesanan/baru");
  });
  test("halaman berikutnya dimuat dengan cursor dan digabung; tombol hilang saat habis", async () => {
    const daftar = vi.fn((cursor?: string) =>
      cursor === undefined ? ok(halaman([ringkasan()], "k2")) : ok(halaman([ringkasan({ corporate_order_id: "b", service_name: "Paket lab" })])),
    );
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("Paket lab")).toBeTruthy();
    expect(screen.getByText("Paket MCU dasar")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith("k2");
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });
  // trace: TD-910 (cari pesanan menurut nomor, TD-854)
  test("cari nomor: Enter mengirim q ke server, hasil kosong menampilkan pesan dan 'Hapus pencarian' yang memuat ulang semua", async () => {
    const lab = ringkasan({ corporate_order_id: "b", service_name: "Paket lab", order_number: "PK-261221-ABCDEF" });
    const daftar = vi.fn((_cursor?: string, q?: string) =>
      q === undefined ? ok(halaman([ringkasan(), lab])) : q === "ABCDEF" ? ok(halaman([lab], "k2")) : ok(halaman([])),
    );
    const { container } = render(<DaftarPesanan csrfToken="c" jedaCari={60_000} klien={klien({ daftar })} />, dalamMain);
    const kotak = await screen.findByRole("searchbox", { name: "Cari nomor pesanan" });
    fireEvent.change(kotak, { target: { value: " ABCDEF " } });
    fireEvent.submit(screen.getByRole("search", { name: "Cari pesanan" }));
    await waitFor(() => {
      expect(screen.queryByText("Paket MCU dasar")).toBeNull();
    });
    expect(daftar).toHaveBeenLastCalledWith(undefined, "ABCDEF");
    // Halaman berikutnya mempertahankan saringan.
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("k2", "ABCDEF");
    });
    fireEvent.change(kotak, { target: { value: "PK-000000" } });
    fireEvent.submit(screen.getByRole("search", { name: "Cari pesanan" }));
    expect(await screen.findByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeTruthy();
    expect(screen.getByRole("searchbox", { name: "Cari nomor pesanan" })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Hapus pencarian" }));
    expect(await screen.findByText("Paket MCU dasar")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith();
    expect(screen.getByRole<HTMLInputElement>("searchbox", { name: "Cari nomor pesanan" }).value).toBe("");
  });
  test("cari nomor: mengetik mengirim setelah jeda; teks di luar huruf, angka, dan tanda hubung tidak dikirim dan diberi petunjuk", async () => {
    const daftar = vi.fn((_cursor?: string, q?: string) => ok(halaman(q === undefined ? [ringkasan()] : [])));
    render(<DaftarPesanan csrfToken="c" jedaCari={0} klien={klien({ daftar })} />);
    const kotak = await screen.findByRole("searchbox", { name: "Cari nomor pesanan" });
    expect(kotak.getAttribute("maxlength")).toBe("16");
    fireEvent.change(kotak, { target: { value: "PK 2612%" } });
    expect(await screen.findByText("Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.")).toBeTruthy();
    expect(kotak.getAttribute("aria-invalid")).toBe("true");
    fireEvent.submit(screen.getByRole("search", { name: "Cari pesanan" }));
    await new Promise((r) => setTimeout(r, 20));
    expect(daftar).toHaveBeenCalledTimes(1);
    fireEvent.change(kotak, { target: { value: "7k3qxp" } });
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(undefined, "7k3qxp");
    });
    expect(screen.queryByText("Nomor pesanan hanya berisi huruf, angka, dan tanda hubung.")).toBeNull();
  });
  // trace: TD-854 (tab status dengan jumlah, TD-501)
  test("tab status: jumlah dari server, memilih tab mengirim status, digabung dengan cari, kaki tabel memakai jumlah tab", async () => {
    const jumlah: JumlahStatusPesanan = {
      total: 24,
      awaiting_payment: 3,
      paid_awaiting_schedule: 2,
      scheduled: 4,
      completed: 14,
      cancelled: 1,
      closed_manually: 0,
    };
    const lunas = ringkasan({ corporate_order_id: "b", service_name: "Paket lunas", status: "paid_awaiting_schedule", order_number: "PK-261221-ABCDEF" });
    const daftar = vi.fn((_cursor?: string, q?: string, status?: string) =>
      ok({
        ...halaman(status === "paid_awaiting_schedule" ? [lunas] : status === "scheduled" ? [] : [ringkasan(), lunas], status === undefined && q === undefined ? "k2" : null),
        jumlah,
      }),
    );
    const { container } = render(<DaftarPesanan csrfToken="c" jedaCari={60_000} klien={klien({ daftar })} />, dalamMain);
    const grup = await screen.findByRole("group", { name: "Saring pesanan menurut status" });
    const tombol = within(grup).getAllByRole("button");
    expect(tombol.map((b) => b.textContent)).toEqual([
      "Semua 24 pesanan",
      "Menunggu pembayaran 3 pesanan",
      "Lunas, menunggu jadwal 2 pesanan",
      "Terjadwal 4 pesanan",
      "Selesai 14 pesanan",
      "Dibatalkan 1 pesanan",
    ]);
    expect(within(grup).getByRole("button", { name: /^Semua/ }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 1–2 dari 24 pesanan");
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.click(within(grup).getByRole("button", { name: /^Lunas, menunggu jadwal/ }));
    await waitFor(() => {
      expect(screen.queryByText("Paket MCU dasar")).toBeNull();
    });
    expect(daftar).toHaveBeenLastCalledWith(undefined, undefined, "paid_awaiting_schedule");
    expect(within(grup).getByRole("button", { name: /^Lunas, menunggu jadwal/ }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 1–1 dari 2 pesanan");
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();

    // Cari di dalam tab: status dan nomor dikirim bersama.
    fireEvent.change(screen.getByRole("searchbox", { name: "Cari nomor pesanan" }), { target: { value: "ABCDEF" } });
    fireEvent.submit(screen.getByRole("search", { name: "Cari pesanan" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(undefined, "ABCDEF", "paid_awaiting_schedule");
    });
    expect(await screen.findByText(/pesanan yang cocok/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^Terjadwal/ }));
    expect(await screen.findByRole("heading", { name: "Tidak ada pesanan dengan nomor itu" })).toBeTruthy();
    expect(screen.getByText(/Pencarian hanya di status Terjadwal\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Hapus pencarian" }));
    expect(await screen.findByRole("heading", { name: "Tidak ada pesanan Terjadwal" })).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith(undefined, undefined, "scheduled");
    fireEvent.click(screen.getByRole("button", { name: "Lihat semua pesanan" }));
    expect(await screen.findByText("Paket MCU dasar")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith();
  });
  test("tab status: halaman berikutnya mempertahankan status; tanpa jumlah dari server tab tidak tampil", async () => {
    const jumlah: JumlahStatusPesanan = { total: 3, awaiting_payment: 3, paid_awaiting_schedule: 0, scheduled: 0, completed: 0, cancelled: 0, closed_manually: 0 };
    const daftar = vi.fn((cursor?: string) => ok({ ...halaman([ringkasan({ corporate_order_id: cursor ?? "a" })], cursor === undefined ? "k2" : null), jumlah }));
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Menunggu pembayaran/ }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith(undefined, undefined, "awaiting_payment");
    });
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith("k2", undefined, "awaiting_payment");
    });
    cleanup();
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([ringkasan()])) })} />);
    await screen.findByText("Paket MCU dasar");
    expect(screen.queryByRole("group", { name: "Saring pesanan menurut status" })).toBeNull();
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 1 pesanan");
  });
  test("tabStatusPesanan: urutan mockup, Ditutup manual hanya bila ada atau dipilih", () => {
    const nol: JumlahStatusPesanan = { total: 0, awaiting_payment: 0, paid_awaiting_schedule: 0, scheduled: 0, completed: 0, cancelled: 0, closed_manually: 0 };
    expect(tabStatusPesanan(nol, null).map((t) => t.kunci)).toEqual([null, "awaiting_payment", "paid_awaiting_schedule", "scheduled", "completed", "cancelled"]);
    expect(tabStatusPesanan({ ...nol, total: 1, closed_manually: 1 }, null).at(-1)).toEqual({ kunci: "closed_manually", label: "Ditutup manual", jumlah: 1 });
    expect(tabStatusPesanan(nol, "closed_manually").at(-1)?.kunci).toBe("closed_manually");
  });
  test("klien: status dikirim bersama q; status_counts dibaca bila lengkap, selain itu diabaikan", async () => {
    const dipanggil: string[] = [];
    const jumlah = { total: 1, awaiting_payment: 1, paid_awaiting_schedule: 0, scheduled: 0, completed: 0, cancelled: 0, closed_manually: 0 };
    const badan: unknown[] = [
      amplop({ items: [], has_more: false, next_cursor: null, status_counts: jumlah }),
      amplop({ items: [], has_more: false, next_cursor: null, status_counts: { ...jumlah, scheduled: -1 } }),
      amplop({ items: [], has_more: false, next_cursor: null, status_counts: { ...jumlah, cancelled: "1" } }),
    ];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${u.pathname}${u.search}`);
      return json(200, badan.shift());
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar(undefined, "PK-26", "awaiting_payment");
    expect(h.ok && h.data.jumlah).toEqual(jumlah);
    const rusak = await k.daftar(undefined, undefined, "scheduled");
    expect(rusak.ok && rusak.data.jumlah).toBeUndefined();
    const salahTipe = await k.daftar();
    expect(salahTipe.ok && salahTipe.data.jumlah).toBeUndefined();
    expect(dipanggil).toEqual([
      "/bff/v1/corporate/orders?limit=20&q=PK-26&status=awaiting_payment",
      "/bff/v1/corporate/orders?limit=20&status=scheduled",
      "/bff/v1/corporate/orders?limit=20",
    ]);
  });
  test("perusahaan tanpa pesanan sama sekali tidak melihat kotak cari", async () => {
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />);
    await screen.findByRole("heading", { level: 2, name: "Belum ada pesanan" });
    expect(screen.queryByRole("searchbox")).toBeNull();
  });
  test("klien: q dikirim sebagai parameter query bersama limit dan cursor", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${u.pathname}${u.search}`);
      return json(200, amplopDaftar([]));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    await k.daftar(undefined, "PK-261221");
    await k.daftar("k2", "PK-261221");
    expect(dipanggil).toEqual(["/bff/v1/corporate/orders?limit=20&q=PK-261221", "/bff/v1/corporate/orders?limit=20&cursor=k2&q=PK-261221"]);
  });
  test("galat halaman berikutnya tampil sebagai pesan; data yang sudah ada tetap", async () => {
    const daftar = (cursor?: string) => (cursor === undefined ? ok(halaman([ringkasan()], "k2")) : Promise.resolve(galat(503, null)));
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("Pesanan berikutnya tidak dapat dimuat")).toBeTruthy();
    expect(screen.getByText("Paket MCU dasar")).toBeTruthy();
  });
  test("perusahaan belum Aktif (403) menampilkan layar akses, bukan data", async () => {
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => Promise.resolve(galat(403, amplopGalat(RC.tidakDiizinkan))) })} />);
    expect(await screen.findByText("Perusahaan Anda belum aktif")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
  test("akun atau perusahaan nonaktif (401 2004) menampilkan layar akun nonaktif", async () => {
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => Promise.resolve(galat(401, amplopGalat(RC.akunNonaktif))) })} />);
    expect(await screen.findByText("Akun atau perusahaan Anda dinonaktifkan")).toBeTruthy();
  });
  test("sesi berakhir (401) mengalihkan ke login", async () => {
    const arahkan = vi.fn();
    render(<DaftarPesanan csrfToken="c" arahkan={arahkan} klien={klien({ daftar: () => Promise.resolve(galat(401, null)) })} />);
    await screen.findByText("Sesi berakhir");
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith("/auth/login"); });
  });
  test("galat lain (503) tampil sebagai pesan tanpa tabel", async () => {
    render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => Promise.resolve(galat(503, null)) })} />);
    expect(await screen.findByText("Daftar pesanan tidak dapat dimuat")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
  test("aksesibilitas: daftar dan keadaan kosong tanpa pelanggaran", async () => {
    const { container, unmount } = render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([ringkasan()], "k2")) })} />, dalamMain);
    await screen.findByRole("table");
    expect(await pelanggaranA11y(container)).toEqual([]);
    unmount();
    const kosong = render(<DaftarPesanan csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />, dalamMain);
    await screen.findByText("Belum ada pesanan");
    expect(await pelanggaranA11y(kosong.container)).toEqual([]);
  });
});

describe("DetailPesanan", () => {
  test("ringkasan, status bersimbol, dan linimasa status terlama dulu; langkah terakhir ditandai", async () => {
    const d = detail({
      status: "paid_awaiting_schedule",
      location_kind: "onsite",
      onsite_address: "Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat",
      status_history: [
        { status: "awaiting_payment", changed_at: "2026-12-01T03:00:00Z" },
        { status: "paid_awaiting_schedule", changed_at: "2026-12-02T04:30:00Z" },
      ],
    });
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(d) })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" })).toBeTruthy();
    // TD-573: pesanan tanpa nomor (data lama) tidak menampilkan baris nomor kosong di kepala.
    expect(screen.queryByText(/Nomor pesanan/)).toBeNull();
    expect(screen.getByText("Lunas, menunggu jadwal", { selector: ".rs-badge span" })).toBeTruthy();
    expect(screen.getByText("Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat")).toBeTruthy();
    expect(screen.getByText("On-site (di kantor perusahaan)")).toBeTruthy();
    expect(screen.getByText("25 orang")).toBeTruthy();
    const linimasa = screen.getByRole("list", { name: "Riwayat status pesanan" });
    const langkah = within(linimasa).getAllByRole("listitem");
    expect(langkah.map((l) => l.textContent)).toEqual([
      "Menunggu pembayaran (1 Des 2026, 10.00 WIB)",
      "Lunas, menunggu jadwal (2 Des 2026, 11.30 WIB)",
    ]);
    expect(langkah[1]?.getAttribute("aria-current")).toBe("step");
    expect(langkah[0]?.getAttribute("aria-current")).toBeNull();
    // Jalan kembali lewat jejak halaman di kepala (tinjauan visual 2026-12-07), bukan tautan "Kembali" kedua.
    expect(screen.queryByRole("link", { name: "Kembali ke daftar pesanan" })).toBeNull();
    expect(document.body.textContent).not.toMatch(/Rp|margin|harga/i);
  });
  // trace: TD-573 (nomor pesanan tampil di kepala detail, di bawah judul)
  test("nomor pesanan tampil di kepala halaman detail", async () => {
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ order_number: "PK-261201-7K3QXP" })) })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" })).toBeTruthy();
    expect(screen.getByText("Nomor pesanan PK-261201-7K3QXP").closest(".rs-page-header")).not.toBeNull();
  });
  // trace: US-1911 AC1 (HR melihat tanggal, jam zona lokasi, dan lokasi setelah Terjadwal)
  test("pesanan terjadwal menampilkan tanggal, jam di zona lokasi, dan alamat pelaksanaan", async () => {
    const d = detail({
      status: "scheduled",
      location_kind: "partner_site",
      schedule: {
        starts_at: "2027-01-11T02:00:00Z",
        time_zone: "Asia/Makassar",
        location_address: "Jl. Contoh Raya No. 10, Denpasar, Bali",
        scheduled_at: "2026-12-20T03:00:00Z",
        revision: 0,
        changed_at: null,
      },
    });
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(d) })} />);
    const panel = await screen.findByRole("region", { name: "Jadwal pelaksanaan" });
    expect(within(panel).getByText("Senin, 11 Januari 2027")).toBeTruthy();
    expect(within(panel).getByText("10.00 WITA")).toBeTruthy();
    expect(within(panel).getByText("Jl. Contoh Raya No. 10, Denpasar, Bali")).toBeTruthy();
    expect(within(panel).queryByText("Jadwal diubah")).toBeNull();
    expect(screen.getByText("Terjadwal", { selector: ".rs-badge span" })).toBeTruthy();
  });
  // trace: KEPUTUSAN-1791 (HR melihat jadwal baru dan entri netral "Jadwal diubah" tanpa sebab internal)
  test("jadwal diubah Ruang Sehat: jadwal terbaru tampil dan linimasa mencatat 'Jadwal diubah' beserta jadwal baru, urut waktu", async () => {
    const d = detail({
      status: "scheduled",
      status_history: [
        { status: "awaiting_payment", changed_at: "2026-12-01T03:00:00Z" },
        { status: "paid_awaiting_schedule", changed_at: "2026-12-02T04:30:00Z" },
        { status: "scheduled", changed_at: "2026-12-03T02:00:00Z" },
      ],
      schedule: {
        starts_at: "2027-01-18T01:00:00Z",
        time_zone: "Asia/Makassar",
        location_address: "Jl. Contoh Raya No. 10, Denpasar, Bali",
        scheduled_at: "2026-12-03T02:00:00Z",
        revision: 1,
        changed_at: "2026-12-05T06:00:00Z",
      },
      schedule_changes: [
        {
          revision: 1,
          changed_at: "2026-12-05T06:00:00Z",
          starts_at: "2027-01-18T01:00:00Z",
          previous_starts_at: "2027-01-11T02:00:00Z",
          time_zone: "Asia/Makassar",
        },
      ],
    });
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(d) })} />);
    const panel = await screen.findByRole("region", { name: "Jadwal pelaksanaan" });
    expect(within(panel).getByText("Senin, 18 Januari 2027")).toBeTruthy();
    expect(within(panel).getByText("09.00 WITA")).toBeTruthy();
    expect(within(panel).getByText("Jadwal diubah")).toBeTruthy();
    const langkah = within(screen.getByRole("list", { name: "Riwayat status pesanan" })).getAllByRole("listitem");
    expect(langkah.map((l) => l.textContent)).toEqual([
      "Menunggu pembayaran (1 Des 2026, 10.00 WIB)",
      "Lunas, menunggu jadwal (2 Des 2026, 11.30 WIB)",
      "Terjadwal (3 Des 2026, 09.00 WIB)",
      "Jadwal diubah menjadi Senin, 18 Januari 2027, 09.00 WITA (5 Des 2026, 13.00 WIB)",
    ]);
    expect(langkah[3]?.getAttribute("aria-current")).toBe("step");
    expect(document.body.textContent).not.toMatch(/klinik menolak|permintaan perusahaan|clinic_declined|company_request/i);
  });
  test("lunas tanpa jadwal: panel menjelaskan jadwal sedang dikonfirmasi; sebelum lunas panel tidak tampil", async () => {
    const { unmount } = render(
      <DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ status: "paid_awaiting_schedule", schedule: null })) })} />,
    );
    const panel = await screen.findByRole("region", { name: "Jadwal pelaksanaan" });
    expect(panel.textContent).toMatch(/mengonfirmasi jadwal pelaksanaan/);
    unmount();
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ status: "awaiting_payment" })) })} />);
    await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" });
    expect(screen.queryByRole("region", { name: "Jadwal pelaksanaan" })).toBeNull();
  });
  // trace: US-1906 AC2 (setiap pesanan terkonfirmasi punya invoice), US-1909, UP-80 (nama status invoice)
  test("invoice yang berlaku tampil dengan nomor, status UP-80, tanggal terbit, jatuh tempo, dan total", async () => {
    const invoice = {
      b2b_invoice_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
      invoice_number: "IV-261206-7K3M9Q",
      status: "overdue" as const,
      issue_date: "2026-12-06",
      due_date: "2026-12-20",
      total_idr: 3_052_500,
    };
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ invoice })) })} />);
    expect(await screen.findByRole("heading", { level: 2, name: "Invoice" })).toBeTruthy();
    expect(screen.getByText("IV-261206-7K3M9Q")).toBeTruthy();
    expect(screen.getByText("Lewat jatuh tempo", { selector: ".rs-badge span" })).toBeTruthy();
    expect(screen.getByText("6 Desember 2026")).toBeTruthy();
    expect(screen.getByText("20 Desember 2026")).toBeTruthy();
    expect(screen.getByText(formatRupiah(3_052_500))).toBeTruthy();
  });
  test("tanpa invoice (null) bagian invoice tidak tampil; status invoice tidak dikenal tampil netral", async () => {
    const { unmount } = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ invoice: null })) })} />);
    await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" });
    expect(screen.queryByRole("heading", { level: 2, name: "Invoice" })).toBeNull();
    unmount();
    expect(labelStatusInvoice("disputed")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(labelStatusInvoice("cancelled").label).toBe("Dibatalkan");
    expect(formatTanggal("2027-03-01")).toBe("1 Maret 2027");
    expect(formatTanggal("2027-13-01")).toBe("2027-13-01");
  });
  test("lokasi di rekanan tidak menampilkan alamat on-site", async () => {
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ onsite_address: "Alamat lama" })) })} />);
    await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" });
    expect(screen.queryByText("Alamat pelaksanaan")).toBeNull();
    expect(screen.queryByText("Alamat lama")).toBeNull();
  });
  test("negatif: pesanan perusahaan lain atau tidak ada (404) = 'Data tidak ditemukan' tanpa membedakan alasan", async () => {
    const detailFn = vi.fn(() => Promise.resolve(galat(404, amplopGalat(RC.tidakDitemukan))));
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: detailFn })} />);
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(detailFn).toHaveBeenCalledWith(ID);
    expect(document.body.textContent).not.toMatch(/tidak berhak|izin|forbidden|403|perusahaan lain/i);
    expect(screen.queryByRole("list")).toBeNull();
  });
  test("perusahaan belum Aktif (403) menampilkan layar akses", async () => {
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => Promise.resolve(galat(403, amplopGalat(RC.tidakDiizinkan))) })} />);
    expect(await screen.findByText("Perusahaan Anda belum aktif")).toBeTruthy();
  });
  test("galat lain (503) tampil sebagai pesan", async () => {
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => Promise.resolve(galat(503, null)) })} />);
    expect(await screen.findByText("Detail pesanan tidak dapat dimuat")).toBeTruthy();
  });
  test("aksesibilitas: detail dan 'Data tidak ditemukan' tanpa pelanggaran", async () => {
    const { container, unmount } = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()) })} />, dalamMain);
    await screen.findByRole("list");
    expect(await pelanggaranA11y(container)).toEqual([]);
    unmount();
    const tidakAda = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => Promise.resolve(galat(404, null)) })} />, dalamMain);
    await screen.findByText("Data tidak ditemukan");
    expect(await pelanggaranA11y(tidakAda.container)).toEqual([]);
  });
});

describe("Batalkan pesanan (US-1920)", () => {
  const INVOICE = {
    b2b_invoice_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
    invoice_number: "IV-261208-7K3M9Q",
    status: "issued" as const,
    issue_date: "2026-12-08",
    due_date: "2026-12-22",
    total_idr: 3_052_500,
  };
  const menunggu = detail({ invoice: INVOICE });
  const batal = detail({
    status: "cancelled",
    invoice: { ...INVOICE, status: "cancelled" },
    status_history: [
      { status: "awaiting_payment", changed_at: "2026-12-08T03:00:00Z" },
      { status: "cancelled", changed_at: "2026-12-08T04:00:00Z" },
    ],
  });
  const PESAN_3133 = "Pesanan ini sudah menerima pembayaran sehingga tidak dapat dibatalkan di sini. Hubungi Layanan Pelanggan.";
  const PESAN_3005 =
    "Pesanan ini tidak lagi menunggu pembayaran atau invoicenya baru saja diubah, sehingga tidak dapat dibatalkan di sini. Hubungi Layanan Pelanggan.";

  // trace: US-1920 AC1 (dialog: invoice ikut batal, tidak dapat dikembalikan), AC2 (pesanan pengganti), AC9
  test("dialog konfirmasi menyebut invoice dan tidak dapat dikembalikan; sesudah batal status Dibatalkan dan tombol pesanan pengganti", async () => {
    const batalkan = vi.fn(() => ok(batal));
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(menunggu), batalkan })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Batalkan pesanan" }));
    const dialog = screen.getByRole("alertdialog", { name: "Batalkan pesanan ini?" });
    expect(dialog.textContent).toContain(`Invoice ${INVOICE.invoice_number} ikut dibatalkan`);
    expect(dialog.textContent).toContain("tidak dapat dikembalikan");
    // "Kembali" menutup tanpa memanggil server.
    fireEvent.click(within(dialog).getByRole("button", { name: "Kembali" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(batalkan).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Batalkan pesanan" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Batalkan pesanan" }));
    expect(await screen.findByText("Pesanan dibatalkan")).toBeTruthy();
    expect(batalkan).toHaveBeenCalledTimes(1);
    expect(batalkan).toHaveBeenCalledWith(ID);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(screen.getByText(`Invoice ${INVOICE.invoice_number} ikut dibatalkan dan tidak perlu dibayar.`, { exact: false })).toBeTruthy();
    expect(screen.getAllByText("Dibatalkan", { selector: ".rs-badge span" })).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Batalkan pesanan" })).toBeNull();
    expect(screen.getByRole("link", { name: "Buat pesanan pengganti" }).getAttribute("href")).toBe(`/pesanan/baru?pengganti=${ID}`);
  });

  // trace: US-1920 AC4 (sudah ada pembayaran, 3133), AC3/AC6 (status lain atau kalah bersaing, 3005)
  test("negatif: ditolak server (3133, 3005) menampilkan arahan Layanan Pelanggan lalu detail dimuat ulang", async () => {
    for (const [kode, pesan] of [
      [RC.pesananSudahDibayar, PESAN_3133],
      [RC.konflikStatus, PESAN_3005],
    ] as const) {
      const detailFn = vi.fn(() => ok(menunggu));
      const batalkan = vi.fn(() => Promise.resolve({ ...galat(409, amplopGalat(kode)), pesan }));
      const { unmount } = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: detailFn, batalkan })} />);
      fireEvent.click(await screen.findByRole("button", { name: "Batalkan pesanan" }));
      fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Batalkan pesanan" }));
      expect(await screen.findByText("Pesanan tidak dibatalkan")).toBeTruthy();
      expect(screen.getByText(pesan)).toBeTruthy();
      await waitFor(() => {
        expect(detailFn).toHaveBeenCalledTimes(2);
      });
      expect(screen.queryByText("Pesanan dibatalkan")).toBeNull();
      expect(screen.queryByRole("alertdialog")).toBeNull();
      unmount();
    }
  });

  // trace: US-1920 AC3 (hanya Menunggu pembayaran yang dapat dibatalkan), AC9 (pesanan Dibatalkan)
  test("tombol batal hanya untuk Menunggu pembayaran; pesanan Dibatalkan menampilkan pesanan pengganti", async () => {
    for (const status of ["paid_awaiting_schedule", "scheduled", "completed"] as const) {
      const { unmount } = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ status, invoice: INVOICE })) })} />);
      await screen.findByRole("heading", { level: 1, name: "Paket MCU dasar" });
      expect(screen.queryByRole("button", { name: "Batalkan pesanan" })).toBeNull();
      expect(screen.queryByRole("link", { name: "Buat pesanan pengganti" })).toBeNull();
      unmount();
    }
    render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(batal) })} />);
    await screen.findByRole("heading", { level: 2, name: "Pesanan pengganti" });
    expect(screen.queryByRole("button", { name: "Batalkan pesanan" })).toBeNull();
    expect(screen.queryByText("Pesanan dibatalkan")).toBeNull();
    expect(screen.getByRole("link", { name: "Buat pesanan pengganti" }).getAttribute("href")).toBe(`/pesanan/baru?pengganti=${ID}`);
  });

  // trace: US-1920 AC7 (pesanan perusahaan lain = 404 "Data tidak ditemukan")
  test("negatif: 404 saat membatalkan tampil 'Data tidak ditemukan'", async () => {
    render(
      <DetailPesanan
        csrfToken="c"
        id={ID}
        klien={klien({ detail: () => ok(menunggu), batalkan: () => Promise.resolve(galat(404, amplopGalat(RC.tidakDitemukan))) })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Batalkan pesanan" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Batalkan pesanan" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
  });

  test("klien: POST /v1/corporate/orders/{id}/cancel lewat BFF dengan CSRF; kode 3133 dan 3005 diberi teks Layanan Pelanggan", async () => {
    const dipanggil: string[] = [];
    let kode: string | null = null;
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname} csrf=${r.headers.get("x-csrf-token") ?? ""}`);
      return kode === null ? json(200, amplop(batal)) : json(409, amplopGalat(kode));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.batalkan(ID);
    expect(h.ok && h.data.status).toBe("cancelled");
    expect(dipanggil).toEqual([`POST /bff/v1/corporate/orders/${ID}/cancel csrf=c`]);
    kode = RC.pesananSudahDibayar;
    expect(await k.batalkan(ID)).toMatchObject({ ok: false, status: 409, kode: "3133", pesan: PESAN_3133 });
    kode = RC.konflikStatus;
    expect(await k.batalkan(ID)).toMatchObject({ ok: false, status: 409, kode: "3005", pesan: PESAN_3005 });
  });

  test("aksesibilitas: dialog terbuka dan pesanan Dibatalkan tanpa pelanggaran", async () => {
    const { unmount } = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(menunggu) })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Batalkan pesanan" }));
    expect(await pelanggaranA11y(document.body)).toEqual([]);
    unmount();
    const b = render(<DetailPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(batal) })} />, dalamMain);
    await screen.findByRole("heading", { level: 2, name: "Pesanan pengganti" });
    expect(await pelanggaranA11y(b.container)).toEqual([]);
  });
});

describe("KehadiranPesanan (US-1912)", () => {
  const P1 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c01";
  const P2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c02";
  const undangan = { status: "accepted" as const, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: false };
  const rekap = (o: Partial<RekapKehadiran> = {}): RekapKehadiran => ({
    counts: { total: 25, attended: 18, absent: 2, not_recorded: 5 },
    items: [
      { participant_id: P1, full_name: "Andi Wijaya", employee_number: "KRY-001", registered: true, invitation: undangan, attendance_status: "attended", attendance_recorded_at: "2027-01-20T02:15:00Z" },
      { participant_id: P2, full_name: "Budi Santoso", employee_number: null, registered: true, invitation: undangan, attendance_status: "not_recorded", attendance_recorded_at: null },
    ],
    next_cursor: null,
    has_more: false,
    ...o,
  });
  const terjadwal = detail({ status: "scheduled" });

  test("model: label kehadiran AC1, status tak dikenal netral; rute tab ter-encode", () => {
    expect(["attended", "absent", "not_recorded"].map((s) => labelStatusKehadiran(s).label)).toEqual(["Hadir", "Tidak hadir", "Belum dicatat"]);
    expect(labelStatusKehadiran("result_ready")).toEqual({ label: "Status belum diketahui", tone: "neutral" });
    expect(labelStatusKehadiran("toString").label).toBe("Status belum diketahui");
    expect(ruteKehadiranPesanan("../x")).toBe("/pesanan/..%2Fx/kehadiran");
  });

  // trace: US-1912 AC1, AC2, AC3, AC5
  test("jumlah seluruh pesanan, daftar tanpa data hasil, dan unduh CSV", async () => {
    const simpan = vi.fn<(b: BerkasKehadiran) => void>();
    const unduhKehadiran = vi.fn(() => ok({ isi: new Blob(["a"]), namaBerkas: "kehadiran-1a2b3c4d.csv" }));
    const { container } = render(
      <KehadiranPesanan csrfToken="c" id={ID} simpan={simpan} klien={klien({ detail: () => ok(terjadwal), kehadiran: () => ok(rekap()), unduhKehadiran })} />,
      dalamMain,
    );
    const ringkas = await screen.findByRole("list", { name: "Jumlah peserta per status kehadiran" });
    expect(within(ringkas).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "Hadir18dari 25 peserta",
      "Tidak hadir2dari 25 peserta",
      "Belum dicatat5dari 25 peserta",
    ]);
    const tabel = screen.getByRole("table", { name: "Kehadiran peserta" });
    expect(within(tabel).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Nama", "Nomor induk karyawan", "Undangan", "Kehadiran"]);
    expect(within(tabel).getByRole("row", { name: /Andi Wijaya/ }).textContent).toContain("Hadir");
    expect(within(tabel).getByRole("row", { name: /Budi Santoso/ }).textContent).toContain("Belum dicatat");
    expect(screen.getByRole("link", { name: "Kehadiran" }).getAttribute("aria-current")).toBe("page");
    // Hanya isi panel (bilah tab memuat tautan "Ringkasan hasil" milik US-1914): rekap kehadiran tidak memuat data hasil.
    const isiPanel = [...container.querySelectorAll(".kp-panel")].map((p) => p.textContent).join(" ");
    expect(isiPanel).not.toMatch(/hasil pemeriksaan:|ringkasan hasil|PDF/i);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Unduh CSV" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledTimes(1);
    });
    expect(simpan.mock.calls[0]?.[0]?.namaBerkas).toBe("kehadiran-1a2b3c4d.csv");
    expect(unduhKehadiran).toHaveBeenCalledWith(ID);
  });

  // TD-1020: di ponsel (<600 px, CSS) hanya kolom Nama dan Kehadiran; nomor induk dan undangan berlabel di bawah nama.
  test("ponsel: kolom sekunder rs-kol-lebar, nomor induk dan undangan berlabel di sel nama", async () => {
    const { container } = render(<KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), kehadiran: () => ok(rekap()) })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
    const kepala = within(tabel).getAllByRole("columnheader");
    expect(kepala.filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Nama", "Kehadiran"]);
    const ringkas = (nama: RegExp) =>
      [...within(tabel).getByRole("rowheader", { name: nama }).querySelectorAll(".rs-ringkas-ponsel > div")].map(
        (d) => `${d.querySelector("dt")?.textContent ?? ""}=${d.querySelector("dd")?.textContent ?? ""}`,
      );
    expect(ringkas(/Andi Wijaya/)).toEqual(["Nomor induk=KRY-001", "Undangan=✓Diterima"]);
    expect(ringkas(/Budi Santoso/)).toEqual(["Nomor induk=-", "Undangan=✓Diterima"]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: KEPUTUSAN-3106, TD-2081 (peserta dihapus/dianonimkan: tanpa nama dan nomor induk, status tetap)
  test("negatif: peserta yang tidak lagi terdaftar tampil tanpa nama dan nomor induk; status kehadiran tetap", async () => {
    const P3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c03";
    const r = rekap();
    const isi: RekapKehadiran = {
      ...r,
      items: [
        ...r.items,
        { participant_id: P3, full_name: null, employee_number: null, registered: false, invitation: undangan, attendance_status: "absent", attendance_recorded_at: "2027-01-20T02:15:00Z" },
      ],
    };
    const { container } = render(<KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), kehadiran: () => ok(isi) })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    const baris = within(tabel).getByRole("row", { name: /Peserta tidak lagi terdaftar/ });
    expect(within(baris).queryByRole("link")).toBeNull();
    const sel = [...baris.querySelectorAll("td")].map((t) => t.textContent);
    expect(sel).toHaveLength(3);
    expect(sel[0]).toBe("-");
    expect(sel[1]).toContain("Diterima");
    expect(sel[2]).toContain("Tidak hadir");
    expect(baris.querySelector(".rs-ringkas-ponsel dd")?.textContent).toBe("-");
    expect(within(tabel).getAllByText("Peserta tidak lagi terdaftar")).toHaveLength(1);
    expect(within(tabel).getByRole("row", { name: /Andi Wijaya/ })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
    // Data tak terduga dari server (registered false tetapi nama terisi) tetap tidak ditampilkan.
    cleanup();
    const bocor: RekapKehadiran = {
      ...r,
      items: [{ participant_id: P3, full_name: "Rahasia Lama", employee_number: "EMP-9", registered: false, invitation: undangan, attendance_status: "absent", attendance_recorded_at: null }],
    };
    render(<KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), kehadiran: () => ok(bocor) })} />, dalamMain);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    expect(screen.queryByText(/Rahasia Lama|EMP-9/)).toBeNull();
  });

  // trace: TD-2321, TD-2420 (kursor keyset: peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama di halaman berikutnya)
  test("negatif: peserta yang sudah tampil lalu muncul lagi tanpa nama di halaman berikutnya hanya tampil sekali", async () => {
    const P3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c03";
    const [andi, budi] = rekap().items;
    if (andi === undefined || budi === undefined) throw new Error("data uji");
    const citra = { ...budi, participant_id: P3, full_name: "Citra Dewi", employee_number: "KRY-003" };
    // Budi dihapus sesudah halaman pertama: halaman berikutnya memuatnya lagi tanpa nama dengan kehadiran terbaru.
    const budiTerhapus = { ...budi, full_name: null, employee_number: null, registered: false, attendance_status: "absent" as const };
    const kehadiran = vi.fn((_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? rekap({ items: [andi, budi], next_cursor: "k1", has_more: true })
          : rekap({ counts: { total: 25, attended: 18, absent: 3, not_recorded: 4 }, items: [citra, budiTerhapus] }),
      ),
    );
    const galatKonsol = vi.spyOn(console, "error").mockImplementation(() => undefined);
    render(<KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), kehadiran })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    expect(within(tabel).getByText("Budi Santoso")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(within(tabel).getByText("Citra Dewi")).toBeTruthy();
    });
    expect(kehadiran).toHaveBeenLastCalledWith(ID, "k1");
    expect(within(tabel).queryByText("Budi Santoso")).toBeNull();
    expect(within(tabel).getAllByText("Peserta tidak lagi terdaftar")).toHaveLength(1);
    const namaBaris = within(tabel)
      .getAllByRole("rowheader")
      .map((r) => r.firstElementChild?.textContent);
    expect(namaBaris).toEqual(["Andi Wijaya", "Citra Dewi", "Peserta tidak lagi terdaftar"]);
    // Baris yang dipertahankan membawa keadaan terbaru dari server.
    expect(within(tabel).getByRole("row", { name: /Peserta tidak lagi terdaftar/ }).textContent).toContain("Tidak hadir");
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 3 dari 25 peserta");
    expect(screen.queryByRole("button", { name: "Tampilkan lebih banyak" })).toBeNull();
    // Tanpa peringatan kunci React ganda.
    expect(galatKonsol.mock.calls.flat().join(" ")).not.toMatch(/same key/);
    galatKonsol.mockRestore();
  });

  test("pesanan belum Terjadwal: penjelasan tanpa memanggil rekap; 409 3290 dari server diperlakukan sama", async () => {
    const kehadiran = vi.fn(() => ok(rekap()));
    render(<KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), kehadiran })} />, dalamMain);
    expect(await screen.findByText("Rekap kehadiran belum tersedia")).toBeTruthy();
    expect(kehadiran).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Unduh CSV" })).toBeNull();
    cleanup();
    render(
      <KehadiranPesanan
        csrfToken="c"
        id={ID}
        klien={klien({ detail: () => ok(terjadwal), kehadiran: () => Promise.resolve(galat(409, amplopGalat(RC.kehadiranBelumTersedia))) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Rekap kehadiran belum tersedia")).toBeTruthy();
  });

  // trace: US-1912 AC4 (pesanan perusahaan lain = tidak ditemukan)
  test("negatif: pesanan perusahaan lain tampil sebagai data tidak ditemukan; galat unduh tampil tanpa berkas", async () => {
    render(
      <KehadiranPesanan csrfToken="c" id={ID} klien={klien({ detail: () => Promise.resolve(galat(404, amplopGalat(RC.tidakDitemukan))) })} />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { name: "Data tidak ditemukan" })).toBeTruthy();
    cleanup();
    const simpan = vi.fn();
    render(
      <KehadiranPesanan
        csrfToken="c"
        id={ID}
        simpan={simpan}
        klien={klien({ detail: () => ok(terjadwal), kehadiran: () => ok(rekap()), unduhKehadiran: () => Promise.resolve(galat(503, null)) })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Unduh CSV" }));
    expect(await screen.findByText("Berkas tidak dapat diunduh")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
  });

  test("klien: rekap dan CSV lewat BFF dengan CSRF; jenis berkas selain CSV dan nama berkas tak aman ditolak", async () => {
    const dipanggil: string[] = [];
    let ekspor = { file_name: "kehadiran-1a2b3c4d.csv", content_type: "text/csv; charset=utf-8", content: "Nama\r\n" };
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? ""}`);
      return json(200, amplop(u.pathname.endsWith("attendance-export") ? ekspor : rekap()));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const r = await k.kehadiran(ID, "k1");
    expect(r.ok && r.data.counts.total).toBe(25);
    const b = await k.unduhKehadiran(ID);
    expect(b.ok && b.data.namaBerkas).toBe("kehadiran-1a2b3c4d.csv");
    expect(b.ok && (await b.data.isi.text())).toBe("Nama\r\n");
    expect(dipanggil).toEqual([
      `GET /bff/v1/corporate/orders/${ID}/attendance?limit=50&cursor=k1 csrf=c`,
      `GET /bff/v1/corporate/orders/${ID}/attendance-export csrf=c`,
    ]);
    ekspor = { ...ekspor, file_name: "../x.csv" };
    const n = await k.unduhKehadiran(ID);
    expect(n.ok && n.data.namaBerkas).toBe("kehadiran.csv");
    ekspor = { ...ekspor, content_type: "text/html" };
    expect(await k.unduhKehadiran(ID)).toMatchObject({ ok: false, status: 502 });
  });
});
