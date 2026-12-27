// trace: ADR-032 7.3 (peran, status); US-1904 AC8; rancangan A32-T15 §3.4, K-13, K-14, K-17, R2.5; review keamanan S-03; TD-251
import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/pemulihan-akses/page.tsx";
import { menuUntuk } from "../../lib/navigasi.ts";
import { AntreanPemulihan } from "./AntreanPemulihan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { pasangLayar } from "../fokus-panel-uji.ts";
import { ID, ID_2, NOMOR_KANTOR, SEKARANG, detail, gagal, isianTerlarang, item, klienUji, ok, pelanggaranA11y } from "./testing/data.ts";

const LP = ["Layanan Pelanggan"] as const;
const VER = ["Verifikator"] as const;

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeAll(() => {
  document.documentElement.lang = "id";
});
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

function tampil(o: Parameters<typeof klienUji>[0] = {}, subPeran: readonly string[] = LP) {
  const k = klienUji(o);
  render(<AntreanPemulihan csrfToken="csrf" subPeran={subPeran} klien={k} jam={() => SEKARANG} />);
  return k;
}

async function bukaDetail() {
  fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
  return screen.findByRole("region", { name: "Detail permintaan" });
}

describe("menu (§3.4)", () => {
  test("menu Pemulihan akses HR hanya untuk Layanan Pelanggan dan Verifikator", () => {
    expect(menuUntuk(LP).map((i) => i.href)).toContain("/pemulihan-akses");
    expect(menuUntuk(VER).map((i) => i.href)).toContain("/pemulihan-akses");
    for (const lain of [["Super Admin"], ["Auditor"], ["Keuangan"], ["Konten"], ["Petugas PDP"], []]) {
      expect(menuUntuk(lain).map((i) => i.href)).not.toContain("/pemulihan-akses");
    }
    expect(menuUntuk(LP).find((i) => i.href === "/pemulihan-akses")?.label).toBe("Pemulihan akses HR");
  });

  test("halaman mengekspor komponen server bawaan", () => {
    expect(typeof halaman.default).toBe("function");
  });
});

describe("antrean (P8a)", () => {
  // trace: TD-1542 (antrean pemulihan akses di ponsel 390 px: Perusahaan, Status, dan Buka tetap; sisanya berlabel)
  test("kolom, badge bersimbol, kanal, waktu WIB; tab bawaan Layanan Pelanggan = Baru", async () => {
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    tampil({ antrean });
    const tabel = await screen.findByRole("table", { name: "Permintaan pemulihan akses HR" });
    const kepala = within(tabel).getAllByRole("columnheader").map((h) => h.textContent);
    expect(kepala.slice(0, 5)).toEqual(["Diperbarui (WIB)", "Perusahaan", "Akun", "Kanal", "Status"]);
    expect(within(tabel).getByText("PT Sintetis Pulih")).toBeTruthy();
    // Akun, kanal, dan waktu di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(within(tabel).getAllByText("b***@contoh.co.id")).toHaveLength(2);
    expect(within(tabel).getAllByText("Formulir publik")).toHaveLength(2);
    expect(within(tabel).getAllByText(/1 Mar 2027, 10\.02 WIB/)).toHaveLength(2);
    periksaTabelRingkas(tabel, {
      tetap: ["Perusahaan", "Status", "Aksi"],
      sembunyi: ["Diperbarui (WIB)", "Akun", "Kanal"],
      label: ["Akun", "Kanal", "Diperbarui"],
    });
    const badge = within(tabel).getByText("Baru").closest(".rs-badge");
    expect(badge?.textContent).toBe("●Baru");
    expect(antrean).toHaveBeenCalledTimes(1);
    expect(antrean).toHaveBeenLastCalledWith({ status: "new" }, undefined);
    expect(screen.getByRole("button", { name: "Baru" }).getAttribute("aria-pressed")).toBe("true");
  });

  test("tab bawaan Verifikator = Terverifikasi; tab Perlu diselidiki memakai investigate=true", async () => {
    const antrean = vi.fn(() => ok({ items: [item({ status: "cancelled", last_reason_code: "owner_token" })], hasMore: false, nextCursor: null }));
    tampil({ antrean }, VER);
    await screen.findByRole("table");
    expect(antrean).toHaveBeenLastCalledWith({ status: "verified" }, undefined);
    fireEvent.click(screen.getByRole("button", { name: "Perlu diselidiki" }));
    await waitFor(() => { expect(antrean).toHaveBeenLastCalledWith({ investigate: true }, undefined); });
    fireEvent.click(screen.getByRole("button", { name: "Semua" }));
    await waitFor(() => { expect(antrean).toHaveBeenLastCalledWith({}, undefined); });
    const tabel = await screen.findByRole("table");
    expect(within(tabel).getByText("Perlu diselidiki").closest(".rs-badge")?.textContent).toBe("!Perlu diselidiki");
  });

  test("negatif S-03: muat halaman, ganti tab, muat lebih banyak, dan hover tidak mengambil detail; tanpa tautan ke rute detail", async () => {
    const detailFn = vi.fn(() => ok(detail()));
    const antrean = vi.fn((_s: unknown, cursor?: string) =>
      ok(cursor === undefined ? { items: [item()], hasMore: true, nextCursor: "k2" } : { items: [item({ request_id: ID_2 })], hasMore: false, nextCursor: null }),
    );
    tampil({ antrean, detail: detailFn });
    await screen.findByRole("table");
    fireEvent.mouseOver(screen.getAllByRole("row").at(1) ?? document.body);
    fireEvent.focus(screen.getByRole("button", { name: /Buka permintaan/ }));
    fireEvent.click(screen.getByRole("button", { name: "Muat lebih banyak" }));
    await waitFor(() => { expect(screen.getAllByRole("button", { name: /Buka permintaan/ })).toHaveLength(2); });
    fireEvent.click(screen.getByRole("button", { name: "Menunggu verifikasi" }));
    await waitFor(() => { expect(antrean).toHaveBeenLastCalledWith({ status: "awaiting_verification" }, undefined); });
    expect(detailFn).not.toHaveBeenCalled();
    expect(document.querySelectorAll("a[href*='pemulihan-akses/']")).toHaveLength(0);
    expect(screen.queryByRole("region", { name: "Detail permintaan" })).toBeNull();
  });

  test("detail diambil sekali hanya saat baris dipilih, dengan keterangan audit log", async () => {
    const detailFn = vi.fn(() => ok(detail()));
    tampil({ detail: detailFn });
    const panel = await bukaDetail();
    expect(detailFn).toHaveBeenCalledTimes(1);
    expect(detailFn).toHaveBeenCalledWith(ID);
    expect(within(panel).getByText("Membuka detail ini tercatat di audit log.")).toBeTruthy();
    expect(within(panel).getByText("Budi Santoso")).toBeTruthy();
    expect(within(panel).getByText("HR aktif lain")).toBeTruthy();
    expect(within(panel).getByText("Pemohon adalah pendaftar perusahaan")).toBeTruthy();
    expect(within(panel).getByText(/J3 dapat dicatat mulai 3 Mar 2027, 10\.00 WIB/)).toBeTruthy();
  });

  test("negatif XSS: isian pemohon berisi markup tetap teks biasa di kotak berlabel belum diverifikasi (R2.5)", async () => {
    const jahat = '<img src=x onerror="alert(1)">';
    tampil({ detail: () => ok(detail({ unverified_requester_input: { name: jahat, note: "<script>alert(2)</script>" } })) });
    const panel = await bukaDetail();
    const kotak = within(panel).getByRole("group", { name: "Isian pemohon, belum diverifikasi" });
    expect(within(kotak).getByText(jahat)).toBeTruthy();
    expect(within(kotak).getByText("<script>alert(2)</script>")).toBeTruthy();
    expect(document.querySelector("img")).toBeNull();
    expect(panel.querySelector("script")).toBeNull();
  });

  test("isian null = Data sudah dimusnahkan", async () => {
    tampil({ detail: () => ok(detail({ unverified_requester_input: { name: null, note: null } })) });
    const panel = await bukaDetail();
    const kotak = within(panel).getByRole("group", { name: "Isian pemohon, belum diverifikasi" });
    expect(within(kotak).getAllByText("Data sudah dimusnahkan").length).toBe(2);
  });

  test("nomor kantor hanya tampil bila ada di respons", async () => {
    tampil();
    let panel = await bukaDetail();
    expect(within(panel).queryByText(NOMOR_KANTOR)).toBeNull();
    expect(within(panel).queryByText("Nomor kantor dari berkas")).toBeNull();
    cleanup();
    tampil({ detail: () => ok(detail({ office_phone: NOMOR_KANTOR })) });
    panel = await bukaDetail();
    expect(within(panel).getByText(NOMOR_KANTOR)).toBeTruthy();
  });

  test("J1 tanpa identitas rekan, verifikasi tercatat, riwayat dengan label alasan, Dicatat oleh Anda", async () => {
    tampil({
      detail: () =>
        ok(
          detail({
            status: "rejected",
            recorded_by_me: true,
            peer_responses: [{ peer_response_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0102", response: "reject", created_at: "2027-03-01T03:40:00Z" }],
            history: [
              { version: 1, from_status: null, to_status: "new", actor_type: "rs_admin", created_at: "2027-03-01T03:00:00Z", reason_code: null },
              { version: 2, from_status: "new", to_status: "rejected", actor_type: "corporate_admin", created_at: "2027-03-01T03:40:00Z", reason_code: "peer_rejected" },
            ],
          }),
        ),
    });
    const panel = await bukaDetail();
    expect(within(panel).getByText("Dicatat oleh Anda")).toBeTruthy();
    expect(within(panel).getByText(/Tolak · 1 Mar 2027, 10\.40 WIB · ID 0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f0102/)).toBeTruthy();
    expect(within(panel).getByText(/Ditolak HR rekan/)).toBeTruthy();
    expect(within(panel).getAllByText("Ditolak").length).toBeGreaterThan(0);
  });

  test("403 antrean = pesan akses", async () => {
    tampil({ antrean: () => gagal(403, amplopGalat(RC.tidakDiizinkan, undefined, "Akses ditolak")) }, ["Super Admin"]);
    expect(await screen.findByText("Akun Anda tidak memiliki akses ke tindakan ini.")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("axe: antrean dan detail tanpa pelanggaran", async () => {
    const { container } = render(
      <AntreanPemulihan csrfToken="csrf" subPeran={LP} klien={klienUji({ detail: () => ok(detail({ office_phone: NOMOR_KANTOR })) })} jam={() => SEKARANG} />,
    );
    await bukaDetail();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});

describe("formulir catat permintaan (P8a)", () => {
  async function bukaFormulir() {
    fireEvent.click(await screen.findByRole("button", { name: "Catat permintaan dari telepon/email" }));
    return screen.findByRole("region", { name: "Catat permintaan dari telepon/email" });
  }

  function isi(form: HTMLElement) {
    fireEvent.click(within(form).getByLabelText("Telepon Layanan Pelanggan"));
    fireEvent.change(within(form).getByLabelText("Email akun HR"), { target: { value: "budi@contoh.co.id" } });
    fireEvent.change(within(form).getByLabelText(/Nama penelepon atau pengirim/), { target: { value: "Budi" } });
    fireEvent.click(within(form).getByLabelText("Nomor WhatsApp hilang"));
  }

  test("hanya untuk Layanan Pelanggan", async () => {
    tampil({}, VER);
    await screen.findByRole("table");
    expect(screen.queryByRole("button", { name: "Catat permintaan dari telepon/email" })).toBeNull();
  });

  test("negatif W8: tanpa isian password, kode, OTP, atau kode pemulihan; pengingat larangan tampil", async () => {
    tampil();
    const form = await bukaFormulir();
    expect(isianTerlarang(form)).toEqual([]);
    expect(form.querySelector("input[type=password]")).toBeNull();
    expect(within(form).getByText("Petugas dilarang meminta atau menerima kode OTP, password, atau kode pemulihan.")).toBeTruthy();
  });

  test("galat klien per isian, fokus ke isian galat pertama, tanpa panggilan API", async () => {
    const catat = vi.fn(() => ok(null));
    tampil({ catat });
    const form = await bukaFormulir();
    fireEvent.click(within(form).getByRole("button", { name: "Catat permintaan" }));
    expect(await within(form).findByText("Pilih kanal.")).toBeTruthy();
    expect(within(form).getByText("Email akun HR wajib diisi.")).toBeTruthy();
    expect(catat).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(within(form).getByLabelText("Telepon Layanan Pelanggan"));
  });

  test("202 = pesan seragam, formulir disembunyikan, email tidak dipantulkan, antrean dimuat ulang", async () => {
    const catat = vi.fn(() => ok(null));
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    tampil({ catat, antrean });
    const form = await bukaFormulir();
    isi(form);
    fireEvent.click(within(form).getByRole("button", { name: "Catat permintaan" }));
    expect(await screen.findByText("Diterima. Bila akun memenuhi syarat, permintaan tercatat dan muncul di antrean.")).toBeTruthy();
    expect(catat).toHaveBeenCalledWith({ channel: "staff_phone", email: "budi@contoh.co.id", requester_name: "Budi", reason_code: "lost_number", note: null });
    expect(screen.queryByRole("region", { name: "Catat permintaan dari telepon/email" })).toBeNull();
    expect(document.body.textContent).not.toContain("budi@contoh.co.id");
    expect(antrean).toHaveBeenCalledTimes(2);
  });

  test.each([
    [404, {}, "Fitur pemulihan akses belum dinyalakan."],
    [409, amplopGalat(RC.pemulihanPemisahanTugas, undefined, "Permintaan ini tidak dapat Anda proses (pemisahan tugas)"), "Email akun HR sama dengan email akun Anda."],
    [429, amplopGalat(RC.terlaluBanyakPermintaan, undefined, "Terlalu banyak permintaan"), "Terlalu banyak permintaan dari akun Anda."],
  ])("galat %i: pesan tepat dan isian tetap ada", async (status, badan, pesan) => {
    tampil({ catat: () => gagal(status, badan, "catat") });
    const form = await bukaFormulir();
    isi(form);
    fireEvent.click(within(form).getByRole("button", { name: "Catat permintaan" }));
    expect(await within(form).findByText(pesan)).toBeTruthy();
    expect((within(form).getByLabelText<HTMLInputElement>("Email akun HR")).value).toBe("budi@contoh.co.id");
  });

  test("axe: formulir catat tanpa pelanggaran (termasuk keadaan galat)", async () => {
    const { container } = render(<AntreanPemulihan csrfToken="csrf" subPeran={LP} klien={klienUji()} jam={() => SEKARANG} />);
    const form = await bukaFormulir();
    fireEvent.click(within(form).getByRole("button", { name: "Catat permintaan" }));
    await within(form).findByText("Pilih kanal.");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});

// trace: TD-2501 (panel detail di bawah tabel di ponsel: digulir ke layar dan fokus ke judul)
describe("panel detail di ponsel", () => {
  test("Buka di ponsel: panel Detail permintaan digulir ke layar dan fokus pindah ke judul permintaan", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      tampil();
      const panel = await bukaDetail();
      const judul = await within(panel).findByRole("heading", { level: 2, name: /^Permintaan / });
      expect(gulir).toHaveBeenCalledTimes(1);
      expect(gulir.mock.contexts[0]).toBe(panel);
      expect(document.activeElement).toBe(judul);
    } finally {
      pulihkan();
    }
  });
});
