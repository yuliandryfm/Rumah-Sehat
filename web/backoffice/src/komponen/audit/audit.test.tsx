import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/audit-log/page.tsx";
import { buatKlienAudit, galatAudit, type KlienAudit } from "../../lib/audit/klien.ts";
import {
  FILTER_KOSONG,
  formatWaktuLokalWib,
  formatWibDetik,
  periksaFilter,
  queryDariFilter,
  waktuWibAkhirKeIso,
  waktuWibKeIso,
  type DetailAudit,
  type ItemAudit,
} from "../../lib/audit/model.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { PanelAuditLog, ringkasFilterAudit } from "./PanelAuditLog.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { pasangLayar } from "../fokus-panel-uji.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const AKTOR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

const item = (o: Partial<ItemAudit> = {}): ItemAudit => ({
  event_id: ID,
  occurred_at: "2027-03-01T01:01:05Z",
  event_code: "e_07",
  action_name: "identity_verification_approved",
  actor_type: "account",
  actor_account_id: AKTOR,
  actor_account_type: "rs_admin",
  actor_roles: ["verifier"],
  object_type: "identity_verification_request",
  object_id: "obj-1",
  subject_id: null,
  subject_count: 0,
  source_component: "backoffice",
  source_ip: "198.51.100.1",
  outcome: "success",
  outcome_reason_code: null,
  correlation_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  ...o,
});

const detail = (o: Partial<DetailAudit> = {}): DetailAudit => ({
  event_id: ID,
  seq: 12,
  occurred_at: "2027-03-01T01:01:05Z",
  recorded_at: "2027-03-01T01:01:06Z",
  event_code: "e_07",
  action_name: "identity_verification_approved",
  actor_type: "account",
  actor_account_id: AKTOR,
  actor_account_type: "rs_admin",
  actor_roles: ["verifier"],
  actor_partner_id: null,
  object_type: "identity_verification_request",
  object_id: "obj-1",
  object_version: 3,
  subject_ids: ["0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e"],
  subject_count: 1,
  tenant_id: null,
  source_component: "backoffice",
  source_ip: "198.51.100.1",
  user_agent: "Mozilla/5.0 uji",
  app_version: "1.2.3",
  changed_fields: ["status", "nik"],
  before_values: { status: "pending", nik: "****8901" },
  after_values: { status: "approved", password: "[DISAMARKAN]" },
  disclosure_recipient: null,
  disclosure_data_categories: [],
  outcome: "success",
  outcome_reason_code: null,
  correlation_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatAudit(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienAudit> = {}): KlienAudit {
  return {
    daftar: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    detail: () => ok(detail()),
    sinkron: () => ok({ last_recorded_at: "2027-03-01T01:01:06Z" }),
    // Bawaan: bukan Auditor (mis. Super Admin): hak ekspor ditolak API.
    bolehEkspor: () => gagal(403),
    ekspor: () => ok({ nama: "audit-log-uji.csv", isi: new Blob(["x"]) }),
    ...o,
  };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

describe("daftar audit log", () => {
  // trace: US-1502 AC1 (tabel berhalaman urut terbaru), D-C10
  test("tabel menampilkan waktu WIB berdetik, event, aktor, objek, hasil, dan IP; waktu sinkron tampil", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("E-07 Verifikasi identitas")).toBeTruthy();
    // Kolom sekunder tampil dua kali di DOM: kolomnya sendiri (desktop) dan ringkasan berlabel (ponsel, TD-1501).
    expect(screen.getAllByText(/1 Mar 2027, 08.01.05 WIB/)).toHaveLength(2);
    expect(screen.getAllByText("Akun (verifier)")).toHaveLength(2);
    expect(screen.getAllByText("identity_verification_request · obj-1")).toHaveLength(2);
    expect(screen.getAllByText("198.51.100.1")).toHaveLength(2);
    expect(screen.getAllByText("Sukses").length).toBeGreaterThan(0);
    expect(screen.getByText(/Event terakhir tersinkron/)).toBeTruthy();
  });

  // trace: US-1502 AC1, US-1503 AC1 (ditemukan E2E backoffice-audit-log AL-6): API menolak permintaan ketiga yang
  // bersamaan per akun (429, MAX_CONCURRENT_PER_ACCOUNT = 2), jadi muatan awal tidak boleh lebih dari dua sekaligus.
  test("muatan awal paling banyak dua permintaan bersamaan; status sinkron diminta sesudahnya", async () => {
    let jalan = 0;
    let puncak = 0;
    const tunda = <T,>(hasil: () => Promise<T>) => async (): Promise<T> => {
      jalan++;
      puncak = Math.max(puncak, jalan);
      await new Promise((r) => setTimeout(r, 20));
      jalan--;
      return hasil();
    };
    const sinkron = vi.fn(tunda(() => ok({ last_recorded_at: "2027-03-01T01:01:06Z" })));
    render(
      <PanelAuditLog
        csrfToken="csrf"
        klien={klienUji({
          daftar: tunda(() => ok({ items: [item()], hasMore: false, nextCursor: null })),
          bolehEkspor: tunda(() => ok(true)),
          sinkron,
        })}
      />,
    );
    expect(await screen.findByText(/Event terakhir tersinkron/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Ekspor CSV" })).toBeTruthy();
    expect(sinkron).toHaveBeenCalledTimes(1);
    expect(puncak).toBeLessThanOrEqual(2);
  });

  test("daftar kosong dibedakan: tanpa filter dan dengan filter", async () => {
    const daftar = vi.fn(() => ok({ items: [] as ItemAudit[], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    expect(await screen.findByText("Belum ada event audit tercatat.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Alamat IP"), { target: { value: "198.51.100.9" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    expect(await screen.findByText("Tidak ada event yang cocok dengan filter ini.")).toBeTruthy();
  });

  // trace: US-1502 AC1 (berhalaman)
  test("muat lebih banyak menambah baris dan meneruskan kursor beserta filter", async () => {
    const daftar = vi
      .fn()
      .mockImplementationOnce(() => ok({ items: [item()], hasMore: true, nextCursor: "9.cur" }))
      .mockImplementationOnce(() => ok({ items: [item({ event_id: "x2", event_code: "e_02" })], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("E-02 Login gagal")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith(FILTER_KOSONG, "9.cur");
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  // trace: US-1502 AC1 (filter rentang waktu, aktor, peran, jenis event, objek, subjek data, hasil, IP)
  test("filter dikirim ke klien dan Atur ulang mengosongkannya", async () => {
    const daftar = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    fireEvent.change(screen.getByLabelText("Dari (WIB)"), { target: { value: "2027-03-01T08:00" } });
    fireEvent.change(screen.getByLabelText("Sampai (WIB)"), { target: { value: "2027-03-02T08:00" } });
    fireEvent.change(screen.getByLabelText("ID akun aktor"), { target: { value: AKTOR } });
    fireEvent.change(screen.getByLabelText("Peran aktor"), { target: { value: "verifier" } });
    fireEvent.change(screen.getByLabelText("Jenis event"), { target: { value: "e_07" } });
    fireEvent.change(screen.getByLabelText("Jenis objek"), { target: { value: "identity_verification_request" } });
    fireEvent.change(screen.getByLabelText("ID objek"), { target: { value: "obj-1" } });
    fireEvent.change(screen.getByLabelText("ID subjek data"), { target: { value: ID } });
    fireEvent.change(screen.getByLabelText("Hasil"), { target: { value: "failure" } });
    fireEvent.change(screen.getByLabelText("Alamat IP"), { target: { value: "198.51.100.1" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(2); });
    expect(daftar).toHaveBeenLastCalledWith(
      {
        dari: "2027-03-01T08:00",
        sampai: "2027-03-02T08:00",
        aktor: AKTOR,
        peran: "verifier",
        jenisEvent: "e_07",
        jenisObjek: "identity_verification_request",
        idObjek: "obj-1",
        subjek: ID,
        hasil: "failure",
        ip: "198.51.100.1",
      },
      undefined,
    );
    fireEvent.click(screen.getByRole("button", { name: "Atur ulang" }));
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(3); });
    expect(daftar).toHaveBeenLastCalledWith(FILTER_KOSONG, undefined);
    expect(screen.getByRole<HTMLInputElement>("textbox", { name: "Alamat IP" }).value).toBe("");
  });

  // trace: TC-US-1502-4 (masukan berbentuk injeksi tidak dikirim)
  test("isian yang salah ditandai per isian dan tidak mencari", async () => {
    const daftar = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    fireEvent.change(screen.getByLabelText("ID akun aktor"), { target: { value: "bukan-uuid" } });
    fireEvent.change(screen.getByLabelText("Peran aktor"), { target: { value: "verifier' OR 1=1" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    expect(await screen.findByText("ID akun harus berupa UUID.")).toBeTruthy();
    expect(screen.getByText(/Peran berupa kode/)).toBeTruthy();
    expect(daftar).toHaveBeenCalledTimes(1);
    expect(screen.getByRole<HTMLInputElement>("textbox", { name: "ID akun aktor" }).getAttribute("aria-invalid")).toBe("true");
  });
});

// trace: TD-2542 (filter Audit log terlipat di ponsel, pola TD-2506; CSS media query dibuktikan E2E AL-2)
describe("filter terlipat di ponsel", () => {
  test("tombol Filter mengendalikan grup isian dan meringkas filter yang DITERAPKAN, bukan isian yang belum dicari", async () => {
    const daftar = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    const tombol = screen.getByRole("button", { name: /^Filter/ });
    const grup = screen.getByRole("group", { name: "Saring audit log" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(tombol.getAttribute("aria-controls")).toBe(grup.id);
    expect(grup.classList.contains("bo-filter-baris--lipat")).toBe(true);
    expect(grup.hasAttribute("data-terbuka")).toBe(false);
    expect(tombol.textContent).toContain("Semua event");
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    expect(grup.hasAttribute("data-terbuka")).toBe(true);
    fireEvent.change(within(grup).getByLabelText("Jenis event"), { target: { value: "e_07" } });
    fireEvent.change(within(grup).getByLabelText("Hasil"), { target: { value: "failure" } });
    // Belum dicari: ringkasan tetap menyebut filter yang sedang berlaku pada tabel.
    expect(tombol.textContent).toContain("Semua event");
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(2); });
    expect(tombol.textContent).toContain("Event: E-07 Verifikasi identitas · Hasil: Gagal");
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    // Cari dan Atur ulang tetap dapat ditekan saat terlipat; Atur ulang mengembalikan ringkasan.
    fireEvent.click(screen.getByRole("button", { name: "Atur ulang" }));
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(3); });
    expect(tombol.textContent).toContain("Semua event");
  });

  test("negatif: isian salah saat filter terlipat membuka panel filter agar pesan galat terlihat, tanpa mencari", async () => {
    const daftar = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    const tombol = screen.getByRole("button", { name: /^Filter/ });
    fireEvent.click(tombol);
    fireEvent.change(screen.getByLabelText("ID akun aktor"), { target: { value: "bukan-uuid" } });
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    expect(await screen.findByText("ID akun harus berupa UUID.")).toBeTruthy();
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("group", { name: "Saring audit log" }).hasAttribute("data-terbuka")).toBe(true);
    expect(daftar).toHaveBeenCalledTimes(1);
  });

  test("ringkasFilterAudit: label dan nilai berurutan, nilai kosong dan spasi dilewati", () => {
    expect(ringkasFilterAudit(FILTER_KOSONG)).toEqual([]);
    expect(ringkasFilterAudit({ ...FILTER_KOSONG, dari: "2027-03-01T08:00", peran: "  ", ip: " 198.51.100.1 ", hasil: "success" })).toEqual([
      "Dari: 1 Mar 2027, 08.00 WIB",
      "Hasil: Sukses",
      "IP: 198.51.100.1",
    ]);
  });

  // trace: TD-2621 (ringkasan filter memakai format tanggal Back Office, bukan YYYY-MM-DD HH:mm mentah)
  test("ringkasan waktu Dari dan Sampai memakai format tanggal Indonesia WIB seperti kolom waktu", async () => {
    expect(ringkasFilterAudit({ ...FILTER_KOSONG, dari: "2027-03-01T08:00", sampai: "2027-12-31T23:59" })).toEqual([
      "Dari: 1 Mar 2027, 08.00 WIB",
      "Sampai: 31 Des 2027, 23.59 WIB",
    ]);
    const daftar = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    const tombol = screen.getByRole("button", { name: /^Filter/ });
    fireEvent.click(tombol);
    fireEvent.change(screen.getByLabelText("Dari (WIB)"), { target: { value: "2027-03-01T08:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => { expect(daftar).toHaveBeenCalledTimes(2); });
    expect(tombol.textContent).toContain("Dari: 1 Mar 2027, 08.00 WIB");
    expect(tombol.textContent).not.toContain("2027-03-01");
  });

  test("negatif: waktu tidak lengkap tidak menjadi tanda hubung, tetap tampil apa adanya", () => {
    expect(formatWaktuLokalWib("2027-03-01T08")).toBe("2027-03-01 08");
    expect(formatWaktuLokalWib("bukan waktu")).toBe("bukan waktu");
    expect(formatWaktuLokalWib("2027-03-01T08:00")).toBe("1 Mar 2027, 08.00 WIB");
  });
});

describe("panel detail", () => {
  // trace: US-1502 AC2 (semua field §7.2 tampil, nilai termasking)
  test("menampilkan semua field PRD §7.2 dan nilai termasking apa adanya dari API", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
    const panel = await screen.findByRole("region", { name: "Detail event" });
    const dalam = within(panel);
    await dalam.findByTestId("detail-event-id");
    for (const label of [
      "ID event",
      "Waktu aksi",
      "Waktu tersimpan",
      "Aktor",
      "Peran aktor",
      "Aksi",
      "Objek",
      "Subjek data",
      "Komponen",
      "Alamat IP",
      "Perangkat atau user agent",
      "Versi aplikasi",
      "Hasil",
      "ID korelasi",
      "Field berubah",
      "Nilai sebelum",
      "Nilai sesudah",
    ]) {
      expect(dalam.getByText(label)).toBeTruthy();
    }
    expect(dalam.getByTestId("detail-event-id").textContent).toBe(ID);
    expect(panel.textContent).toContain("****8901");
    expect(panel.textContent).toContain("[DISAMARKAN]");
    expect(panel.textContent).toContain("1 Mar 2027, 08.01.06 WIB");
    expect(panel.textContent).toContain("versi 3");
  });

  // trace: US-1502 AC2 (review kode F-1: urutan permintaan detail)
  test("detail yang selesai terlambat tidak menimpa event yang dibuka belakangan", async () => {
    const B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a99";
    const tunda: Record<string, (d: DetailAudit) => void> = {};
    const detailFn = vi.fn(
      (id: string) =>
        new Promise<{ ok: true; data: DetailAudit }>((res) => {
          tunda[id] = (d) => { res({ ok: true, data: d }); };
        }),
    );
    const daftar = () => ok({ items: [item(), item({ event_id: B, event_code: "e_02" })], hasMore: false, nextCursor: null });
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar, detail: detailFn })} />);
    const tombol = await screen.findAllByRole("button", { name: /Lihat/ });
    const [satu, dua] = tombol;
    if (satu === undefined || dua === undefined) throw new Error("tombol tidak ada");
    fireEvent.click(satu);
    fireEvent.click(dua);
    // B selesai dulu, lalu A (yang lebih lama dibuka) selesai belakangan.
    tunda[B]?.(detail({ event_id: B, event_code: "e_02" }));
    expect((await screen.findByTestId("detail-event-id")).textContent).toBe(B);
    tunda[ID]?.(detail({ event_id: ID }));
    await Promise.resolve();
    await Promise.resolve();
    expect(screen.getByTestId("detail-event-id").textContent).toBe(B);
  });

  // trace: US-1504 AC1 (tidak ada tombol ubah/hapus di mana pun), US-1503 AC2 (Super Admin tanpa tombol ekspor)
  test("tanpa hak ekspor (Super Admin): tidak ada tombol ubah, hapus, atau ekspor di daftar maupun detail", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
    await screen.findByTestId("detail-event-id");
    const nama = screen.getAllByRole("button").map((b) => b.textContent);
    for (const n of nama) {
      expect(n).not.toMatch(/ubah|edit|hapus|delete|ekspor|export|unduh/i);
    }
  });

  // TD-651: tanpa detail terbuka tabel memakai satu kolom penuh; membuka detail kembali ke dua kolom.
  test("tata letak satu kolom saat detail tertutup, dua kolom saat detail terbuka", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    const wadah = (await screen.findByRole("region", { name: "Hasil audit log" })).parentElement;
    expect(wadah?.className).toBe("bo-verif bo-verif--tunggal");
    fireEvent.click(screen.getByRole("button", { name: /Lihat/ }));
    await screen.findByTestId("detail-event-id");
    expect(wadah?.className).toBe("bo-verif");
    fireEvent.click(screen.getByRole("button", { name: "Tutup" }));
    expect(wadah?.className).toBe("bo-verif bo-verif--tunggal");
  });

  test("menutup panel membuang isi detail dari DOM; tidak ada penyimpanan peramban", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
    await screen.findByTestId("detail-event-id");
    fireEvent.click(screen.getByRole("button", { name: "Tutup" }));
    expect(screen.queryByTestId("detail-event-id")).toBeNull();
    expect(document.body.textContent).not.toContain("****8901");
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  test("galat memuat detail tampil sebagai pesan tanpa isi respons", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ detail: () => gagal(404) })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
    expect(await screen.findByText("Event tidak ditemukan.")).toBeTruthy();
  });
});

describe("ekspor CSV (US-1503)", () => {
  const berkas = () => ok({ nama: "audit-log-20270301T010000Z.csv", isi: new Blob(["event_id\r\n"]) });

  // trace: US-1503 AC2 (Super Admin tidak mendapat tombol ekspor), TC-US-1503-2
  test("tombol ekspor tidak tampil bila API menolak hak ekspor", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor: () => gagal(403) })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    await waitFor(() => { expect(screen.queryByRole("button", { name: "Ekspor CSV" })).toBeNull(); });
  });

  // trace: US-1503 AC2 (penolakan sub-peran tetap senyap), TD-650
  test("403 sub-peran: tanpa tombol dan tanpa pesan pemeriksaan hak ekspor", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor: () => gagal(403) })} />);
    await screen.findByText("E-07 Verifikasi identitas");
    await waitFor(() => { expect(screen.queryByRole("button", { name: "Ekspor CSV" })).toBeNull(); });
    expect(screen.queryByText("Hak ekspor belum dapat diperiksa")).toBeNull();
    expect(screen.queryByRole("button", { name: "Periksa lagi" })).toBeNull();
  });

  // trace: US-1503 AC1, TD-650: pemeriksaan hak ekspor gagal karena batas laju, database audit, atau CSRF tidak boleh
  // membuat tombol hilang tanpa penjelasan; pemeriksaan ulang yang berhasil memunculkan tombol dan menghapus pesan.
  test.each([
    [429, undefined, /Terlalu banyak permintaan/],
    [503, undefined, /Database audit sedang tidak tersedia/],
    [403, RC.csrfDitolak, /tidak dapat diverifikasi/],
  ] as const)("hak ekspor gagal %i: pesan status, tombol tetap tersembunyi, Periksa lagi memulihkan", async (status, kode, pesan) => {
    let panggilan = 0;
    const bolehEkspor = vi.fn(() => (++panggilan === 1 ? gagal(status, kode) : ok(true)));
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor })} />);
    const peringatan = (await screen.findByText("Hak ekspor belum dapat diperiksa")).closest("[role=status]");
    expect(peringatan).not.toBeNull();
    expect(within(peringatan as HTMLElement).getByText(pesan)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Ekspor CSV" })).toBeNull();
    // Daftar tetap tampil: kegagalan hak ekspor tidak memblokir layar.
    expect(within(screen.getByRole("table")).getByText("E-07 Verifikasi identitas")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Periksa lagi" }));
    expect(await screen.findByRole("button", { name: "Ekspor CSV" })).toBeTruthy();
    expect(screen.queryByText("Hak ekspor belum dapat diperiksa")).toBeNull();
    expect(bolehEkspor).toHaveBeenCalledTimes(2);
  });

  // NEGATIF TD-650: pemeriksaan ulang yang dijawab 403 sub-peran menghapus pesan tanpa memunculkan tombol.
  test("Periksa lagi yang dijawab 403 sub-peran: pesan hilang, tombol tetap tidak ada", async () => {
    let panggilan = 0;
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor: () => (++panggilan === 1 ? gagal(429) : gagal(403)) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Periksa lagi" }));
    await waitFor(() => { expect(screen.queryByText("Hak ekspor belum dapat diperiksa")).toBeNull(); });
    expect(screen.queryByRole("button", { name: "Ekspor CSV" })).toBeNull();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });

  // trace: US-1503 AC1 (Auditor mengekspor hasil filter yang sedang diterapkan), TC-US-1503-1
  test("Auditor melihat tombol, mengekspor filter yang diterapkan, dan berkas disimpan", async () => {
    const ekspor = vi.fn(berkas);
    const simpan = vi.fn();
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor: () => ok(true), ekspor })} simpanBerkas={simpan} />);
    await screen.findByText("E-07 Verifikasi identitas");
    fireEvent.change(screen.getByLabelText("Jenis event"), { target: { value: "e_07" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => { expect(screen.getByRole("button", { name: "Ekspor CSV" })).toBeTruthy(); });
    // Isian yang belum dicari tidak ikut diekspor.
    fireEvent.change(screen.getByLabelText("Hasil"), { target: { value: "failure" } });
    fireEvent.click(screen.getByRole("button", { name: "Ekspor CSV" }));
    expect(await screen.findByText("Berkas CSV diunduh. Peristiwa ekspor sudah tercatat.")).toBeTruthy();
    expect(ekspor).toHaveBeenCalledWith({ ...FILTER_KOSONG, jenisEvent: "e_07" });
    expect(simpan).toHaveBeenCalledTimes(1);
    expect(simpan.mock.calls[0]?.[0]).toBe("audit-log-20270301T010000Z.csv");
  });

  test("ekspor ditolak (terlalu banyak baris) tampil sebagai pesan dan tidak menyimpan berkas", async () => {
    const simpan = vi.fn();
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ bolehEkspor: () => ok(true), ekspor: () => gagal(422, RC.dataTidakValid) })} simpanBerkas={simpan} />);
    fireEvent.click(await screen.findByRole("button", { name: "Ekspor CSV" }));
    expect(await screen.findByText("Ekspor gagal")).toBeTruthy();
    expect(simpan).not.toHaveBeenCalled();
  });

  test("klien: GET /audit-export dengan filter yang sama, nama berkas dari Content-Disposition, dan 422 dipetakan", async () => {
    const dipanggil: Request[] = [];
    let status = 200;
    const fetchUji = ((r: Request) => {
      dipanggil.push(r);
      return Promise.resolve(
        status === 200
          ? new Response("event_id\r\n", {
              status,
              headers: { "content-type": "text/csv; charset=utf-8", "content-disposition": 'attachment; filename="audit-log-20270301T010000Z.csv"' },
            })
          : new Response(JSON.stringify(amplopGalat(RC.dataTidakValid)), { status, headers: { "content-type": "application/json" } }),
      );
    }) as unknown as typeof fetch;
    const klien = buatKlienAudit("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    const h = await klien.ekspor({ ...FILTER_KOSONG, jenisEvent: "e_12", dari: "2027-03-01T08:00" });
    expect(h.ok && h.data.nama).toBe("audit-log-20270301T010000Z.csv");
    const u = new URL(dipanggil[0]?.url ?? "");
    expect(u.pathname).toBe("/bff/backoffice/v1/audit-export");
    expect(u.searchParams.get("event_code")).toBe("e_12");
    expect(u.searchParams.get("occurred_from")).toBe("2027-03-01T08:00:00+07:00");
    expect(u.searchParams.has("limit") || u.searchParams.has("cursor")).toBe(false);
    expect(dipanggil[0]?.method).toBe("GET");
    status = 422;
    const g = await klien.ekspor(FILTER_KOSONG);
    expect(!g.ok && g.status).toBe(422);
    expect(!g.ok && g.pesan).toMatch(/hasilnya terlalu banyak untuk satu berkas/);
    status = 403;
    const t = await klien.bolehEkspor();
    expect(!t.ok && t.status).toBe(403);
  });
});

describe("akses dan galat", () => {
  // trace: US-1502 AC3 (selain Auditor dan Super Admin ditolak)
  test("403 menampilkan layar tanpa akses dan tidak ada data", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.queryByRole("button", { name: "Cari" })).toBeNull();
  });

  test("403 karena CSRF bukan soal sub-peran", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar: () => gagal(403, RC.csrfDitolak) })} />);
    expect(await screen.findByText(/tidak dapat diverifikasi/)).toBeTruthy();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });

  test("503 dan 422 memakai teks dari status; isi respons tidak dicatat ke console", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ daftar: () => gagal(503) })} />);
    expect(await screen.findByText(/Database audit sedang tidak tersedia/)).toBeTruthy();
    expect(galatAudit(422, amplopGalat(RC.dataTidakValid, [{ message: "NIK 3174012345678901" }])).pesan).not.toContain("3174");
    for (const s of Object.values(konsol)) expect(s).not.toHaveBeenCalled();
  });

  test("jaringan putus menjadi 503, bukan pengecualian", async () => {
    const klien = buatKlienAudit("csrf", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("putus"))) as unknown as typeof fetch });
    const h = await klien.daftar(FILTER_KOSONG);
    expect(h.ok).toBe(false);
    if (!h.ok) expect(h.status).toBe(503);
  });

  test("halaman server tanpa sesi gagal tertutup (mengalihkan ke login)", async () => {
    await expect(halaman.default()).rejects.toBeDefined();
  });

  test("menu Audit log hanya untuk Auditor dan Super Admin", () => {
    const href = (s: string[]) => menuUntuk(s, ITEM_NAV).map((i) => i.href);
    expect(href(["Auditor"])).toContain("/audit-log");
    expect(href(["Super Admin"])).toContain("/audit-log");
    for (const peran of ["Verifikator", "Layanan Pelanggan", "Keuangan", "Konten", "Petugas PDP"]) {
      expect(href([peran])).not.toContain("/audit-log");
    }
  });
});

describe("klien dan model", () => {
  test("klien hanya-baca: GET ke /bff dengan query tersandi, tanpa metode ubah atau hapus", async () => {
    const dipanggil: Request[] = [];
    const fetchUji = ((r: Request) => {
      dipanggil.push(r);
      return Promise.resolve(
        new Response(JSON.stringify(amplopDaftar([], { has_more: false, next_cursor: null })), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );
    }) as unknown as typeof fetch;
    const klien = buatKlienAudit("csrf-uji", { basis: "http://bff.test/bff", fetch: fetchUji });
    await klien.daftar({ ...FILTER_KOSONG, dari: "2027-03-01T08:00", ip: "2001:db8::1" }, "5.cur");
    await klien.detail(ID);
    await klien.sinkron();
    expect(dipanggil.map((r) => r.method)).toEqual(["GET", "GET", "GET"]);
    const [satu, dua] = dipanggil;
    if (satu === undefined || dua === undefined) throw new Error("permintaan tidak terkirim");
    const u = new URL(satu.url);
    expect(u.pathname).toBe("/bff/backoffice/v1/audit-events");
    expect(u.searchParams.get("occurred_from")).toBe("2027-03-01T08:00:00+07:00");
    expect(u.searchParams.get("source_ip")).toBe("2001:db8::1");
    expect(u.searchParams.get("cursor")).toBe("5.cur");
    expect(u.searchParams.get("limit")).toBe("20");
    expect(new URL(dua.url).pathname).toBe(`/bff/backoffice/v1/audit-events/${ID}`);
    expect(satu.headers.get("x-csrf-token")).toBe("csrf-uji");
    expect(Object.keys(klien).sort()).toEqual(["bolehEkspor", "daftar", "detail", "ekspor", "sinkron"]);
  });

  test("query hanya memuat isian yang terisi dan memangkas spasi", () => {
    expect(queryDariFilter(FILTER_KOSONG)).toEqual({});
    expect(queryDariFilter({ ...FILTER_KOSONG, aktor: ` ${AKTOR} `, hasil: "failure" })).toEqual({ actor_account_id: AKTOR, outcome: "failure" });
    expect(waktuWibKeIso("2027-03-01T08:00")).toBe("2027-03-01T08:00:00+07:00");
    // F-2: batas atas inklusif mencakup seluruh menit yang dipilih.
    expect(waktuWibAkhirKeIso("2027-03-01T08:00")).toBe("2027-03-01T08:00:59.999999+07:00");
    expect(queryDariFilter({ ...FILTER_KOSONG, dari: "2027-03-01T08:00", sampai: "2027-03-01T08:00" })).toEqual({
      occurred_from: "2027-03-01T08:00:00+07:00",
      occurred_to: "2027-03-01T08:00:59.999999+07:00",
    });
  });

  test("periksaFilter menolak bentuk salah dan rentang terbalik", () => {
    expect(periksaFilter(FILTER_KOSONG)).toEqual({});
    const g = periksaFilter({
      ...FILTER_KOSONG,
      dari: "2027-03-02T08:00",
      sampai: "2027-03-01T08:00",
      aktor: "x",
      subjek: "y",
      peran: "A B",
      jenisObjek: "a;b",
      idObjek: "x' OR '1",
      ip: "1.2.3.4; drop",
    });
    expect(Object.keys(g).sort()).toEqual(["aktor", "idObjek", "ip", "jenisObjek", "peran", "sampai", "subjek"]);
  });

  test("waktu berlabel WIB", () => {
    expect(formatWibDetik("2027-03-01T01:01:05Z")).toBe("1 Mar 2027, 08.01.05 WIB");
    expect(formatWibDetik(null)).toBe("-");
    expect(formatWibDetik("bukan-waktu")).toBe("-");
  });
});

// trace: TD-1501 (tabel audit log di ponsel 390 px tanpa gulir samping, pola tabel ringkas KEPUTUSAN-2220)
describe("tabel audit log di ponsel", () => {
  test("Event, Hasil, dan Aksi tetap; waktu, aktor, objek, dan IP berlabel di bawah event", async () => {
    render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
    await screen.findByText("E-07 Verifikasi identitas");
    periksaTabelRingkas(screen.getByRole("table", { name: "Audit log, terbaru lebih dulu" }), {
      tetap: ["Event", "Hasil", "Aksi"],
      sembunyi: ["Waktu (WIB)", "Aktor", "Objek", "Alamat IP"],
      label: ["Waktu", "IP", "Aktor", "Objek"],
    });
  });
});

// trace: TD-2620 (standar TD-2501: panel detail di bawah tabel di ponsel digulir ke layar dan fokus ke judul)
describe("panel detail event di ponsel", () => {
  test("Lihat di ponsel: panel Detail event digulir ke layar setelah detail tiba dan fokus pindah ke judul event", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
      fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
      const panel = await screen.findByRole("region", { name: "Detail event" });
      await within(panel).findByTestId("detail-event-id");
      await waitFor(() => { expect(gulir).toHaveBeenCalledTimes(1); });
      expect(gulir.mock.contexts[0]).toBe(panel);
      expect(gulir.mock.calls[0]?.[0]).toEqual({ block: "start", behavior: "smooth" });
      expect(document.activeElement).toBe(within(panel).getByRole("heading", { level: 2 }));
    } finally {
      pulihkan();
    }
  });

  test("negatif: detail gagal dimuat di ponsel: panel tetap digulir dan menerima fokus agar galatnya terbaca", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true, kurangiGerak: true });
    try {
      render(<PanelAuditLog csrfToken="csrf" klien={klienUji({ detail: () => gagal(500) })} />);
      fireEvent.click(await screen.findByRole("button", { name: /Lihat/ }));
      const panel = await screen.findByRole("region", { name: "Detail event" });
      await within(panel).findByText("Detail gagal dimuat");
      await waitFor(() => { expect(gulir).toHaveBeenCalledTimes(1); });
      expect(gulir.mock.calls[0]?.[0]).toEqual({ block: "start", behavior: "auto" });
      expect(document.activeElement).toBe(panel);
    } finally {
      pulihkan();
    }
  });

  test("negatif: desktop (panel di samping tabel) tidak digulir dan fokus tidak dipindah", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: false });
    try {
      render(<PanelAuditLog csrfToken="csrf" klien={klienUji()} />);
      const tombol = await screen.findByRole("button", { name: /Lihat/ });
      tombol.focus();
      fireEvent.click(tombol);
      await within(await screen.findByRole("region", { name: "Detail event" })).findByTestId("detail-event-id");
      expect(gulir).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(tombol);
    } finally {
      pulihkan();
    }
  });
});
