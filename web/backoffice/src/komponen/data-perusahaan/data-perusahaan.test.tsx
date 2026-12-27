import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/perubahan-data-perusahaan/page.tsx";
import { buatKlienDataPerusahaan, galatDataPerusahaan, type KlienDataPerusahaan } from "../../lib/data-perusahaan/klien.ts";
import { bisaDitetapkan, nibSah, ringkasField, type DaftarHr, type DetailPerubahan, type ItemAntreanPerubahan } from "../../lib/data-perusahaan/model.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { PanelDataPerusahaan } from "./PanelDataPerusahaan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { pasangLayar } from "../fokus-panel-uji.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PT = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const HR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";
const NPWP_LAMA = "0000000000000001";
const NPWP_BARU = "0000000000000099";

const item = (o: Partial<ItemAntreanPerubahan> = {}): ItemAntreanPerubahan => ({
  legal_change_request_id: ID,
  corporate_client_id: PT,
  legal_name: "PT Sintetis Sejahtera",
  changed_fields: ["legal_name", "npwp"],
  submitted_at: "2027-03-01T01:01:00Z",
  ...o,
});
const detail = (o: Partial<DetailPerubahan> = {}): DetailPerubahan => ({
  legal_change_request_id: ID,
  corporate_client_id: PT,
  company_status: "active",
  status: "pending",
  current_legal_name: "PT Sintetis Sejahtera",
  current_nib: "9120000000001",
  current_npwp: NPWP_LAMA,
  new_legal_name: "PT Sintetis Makmur",
  new_nib: null,
  new_npwp: NPWP_BARU,
  documents: ["npwp"],
  submitted_at: "2027-03-01T01:01:00Z",
  submitted_by: "Sari HR",
  decided_at: null,
  rejection_reason: null,
  nib_in_use_by_active_company: false,
  can_decide: true,
  submitted_by_related_staff: false,
  ...o,
});
const daftarHr = (o: Partial<DaftarHr> = {}): DaftarHr => ({
  company: { corporate_client_id: PT, legal_name: "PT Sintetis Sejahtera", status: "active" },
  active_super_admins: 1,
  members: [
    { corporate_member_id: "m-sa", display_name: "Budi Admin", email_masked: "b***@contoh.co.id", role: "super_admin", account_active: true },
    { corporate_member_id: HR, display_name: "Sari HR", email_masked: "s***@contoh.co.id", role: "hr", account_active: true },
    { corporate_member_id: "m-non", display_name: "Tono", email_masked: "t***@contoh.co.id", role: "hr", account_active: false },
  ],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatDataPerusahaan(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienDataPerusahaan> = {}): KlienDataPerusahaan {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    alasanTolak: () => ok([{ code: "company_data_mismatch", label: "Data perusahaan tidak sesuai dengan dokumen" }]),
    detail: () => ok(detail()),
    dokumenUrl: () => ok({ url: "https://neo.example.test/d?X-Sig=r", expires_at: new Date(Date.now() + 60_000).toISOString(), mime_type: "image/jpeg", size_bytes: 10 }),
    setujui: () => ok({ legal_change_request_id: ID, status: "approved" as const, decided_at: "2027-03-01T02:00:00Z" }),
    tolak: () => ok({ legal_change_request_id: ID, status: "rejected" as const, decided_at: "2027-03-01T02:00:00Z" }),
    cariPerusahaan: () => ok([{ corporate_client_id: PT, legal_name: "PT Sintetis Sejahtera", status: "active" as const }]),
    daftarHr: () => ok(daftarHr()),
    tetapkan: () => ok({ assignment_id: "a", corporate_member_id: HR, assigned_at: "2027-03-01T02:00:00Z" }),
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

async function bukaPanel(k: KlienDataPerusahaan) {
  render(<PanelDataPerusahaan csrfToken="csrf" klien={k} />);
  fireEvent.click(await screen.findByRole("button", { name: /Buka\s*pengajuan/ }));
  return screen.findByRole("region", { name: "Detail pengajuan" });
}

describe("model dan navigasi", () => {
  test("ringkasan field, NIB sah, HR yang dapat ditetapkan; menu hanya Verifikator; halaman ada", () => {
    expect(ringkasField(["legal_name", "npwp"])).toBe("Nama badan usaha, NPWP");
    expect(nibSah("9120000000001")).toBe(true);
    expect(nibSah("912")).toBe(false);
    const m = daftarHr().members;
    expect(m.map(bisaDitetapkan)).toEqual([false, true, false]);
    expect(ITEM_NAV.some((i) => i.href === "/perubahan-data-perusahaan")).toBe(true);
    expect(menuUntuk(["Verifikator"]).some((i) => i.href === "/perubahan-data-perusahaan")).toBe(true);
    expect(menuUntuk(["Layanan Pelanggan"]).some((i) => i.href === "/perubahan-data-perusahaan")).toBe(false);
    expect(typeof halaman.default).toBe("function");
  });
});

describe("antrean dan keputusan", () => {
  test("antrean tanpa NIB/NPWP; detail membandingkan data lama dan baru; setujui menyegarkan antrean", async () => {
    const setujui = vi.fn(() => ok({ legal_change_request_id: ID, status: "approved" as const, decided_at: "2027-03-01T02:00:00Z" }));
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelDataPerusahaan csrfToken="csrf" klien={klienUji({ setujui, antrean })} />);
    // Ringkasan perubahan di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(await screen.findAllByText("Nama badan usaha, NPWP")).toHaveLength(2);
    periksaTabelRingkas(screen.getByRole("table", { name: "Antrean perubahan data perusahaan" }), {
      tetap: ["Badan usaha", "Aksi"],
      sembunyi: ["Diajukan (WIB)", "Yang berubah"],
      label: ["Yang berubah", "Diajukan"],
    });
    expect(document.body.textContent).not.toContain(NPWP_LAMA);
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*pengajuan/ }));
    const panel = await screen.findByRole("region", { name: "Detail pengajuan" });
    expect(within(panel).getByTestId("lama-npwp").textContent).toBe(NPWP_LAMA);
    expect(within(panel).getByTestId("baru-npwp").textContent).toBe(NPWP_BARU);
    expect(within(panel).getByTestId("baru-legal_name").textContent).toBe("PT Sintetis Makmur");
    expect(within(panel).queryByTestId("baru-nib")).toBeNull();
    // Ponsel (TD-1701): tabel banding memakai pola tabel ringkas; nilai lama dan baru berlabel di bawah nama data.
    const banding = within(panel).getByRole("table", { name: "Perubahan yang diajukan" });
    periksaTabelRingkas(banding, { tetap: ["Data"], sembunyi: ["Saat ini", "Diajukan"], label: ["Saat ini", "Diajukan"] });
    const ringkasNpwp = [...banding.querySelectorAll("tbody tr")].find((b) => b.querySelector("th")?.textContent.startsWith("NPWP") === true);
    expect(ringkasNpwp?.querySelector(".rs-ringkas-ponsel")?.textContent).toBe(`Saat ini${NPWP_LAMA}Diajukan${NPWP_BARU}`);
    fireEvent.click(within(panel).getByRole("button", { name: "Setujui perubahan" }));
    expect(await screen.findByText(/Perubahan disetujui/)).toBeTruthy();
    expect(setujui).toHaveBeenCalledWith(ID);
    expect(antrean).toHaveBeenCalledTimes(2);
    // Data sensitif dibuang saat panel ditutup.
    expect(document.body.textContent).not.toContain(NPWP_BARU);
  });

  test("tolak wajib alasan; dikirim dengan kode alasan", async () => {
    const tolak = vi.fn(() => ok({ legal_change_request_id: ID, status: "rejected" as const, decided_at: "2027-03-01T02:00:00Z" }));
    const panel = await bukaPanel(klienUji({ tolak }));
    fireEvent.click(within(panel).getByRole("button", { name: "Tolak" }));
    expect((await within(panel).findByRole("alert")).textContent).toContain("Pilih alasan");
    fireEvent.change(within(panel).getByLabelText("Alasan penolakan"), { target: { value: "company_data_mismatch" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Tolak" }));
    expect(await screen.findByText(/Pengajuan ditolak/)).toBeTruthy();
    expect(tolak).toHaveBeenCalledWith(ID, "company_data_mismatch");
  });

  test("pemisahan tugas dan NIB dipakai: peringatan tampil; staf terkait tidak bisa memutuskan", async () => {
    const panel = await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, submitted_by_related_staff: true })) }));
    expect(within(panel).getByText("Pemisahan tugas")).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Setujui perubahan" })).toBeNull();
    cleanup();
    const p2 = await bukaPanel(klienUji({ detail: () => ok(detail({ new_nib: "9120000000777", nib_in_use_by_active_company: true })) }));
    expect(within(p2).getByText("NIB baru sudah dipakai perusahaan Aktif lain")).toBeTruthy();
    expect(within(p2).getByRole<HTMLButtonElement>("button", { name: "Setujui perubahan" }).disabled).toBe(true);
  });

  test("negatif: 409 sudah diputuskan mengunci panel; 409 3117 tampil pesan pemisahan tugas", async () => {
    const panel = await bukaPanel(klienUji({ setujui: () => gagal(409, RC.konflikStatus) }));
    fireEvent.click(within(panel).getByRole("button", { name: "Setujui perubahan" }));
    expect(await within(panel).findByText("Pengajuan sudah diputuskan")).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Setujui perubahan" })).toBeNull();
    cleanup();
    const p2 = await bukaPanel(klienUji({ setujui: () => gagal(409, RC.pemulihanPemisahanTugas) }));
    fireEvent.click(within(p2).getByRole("button", { name: "Setujui perubahan" }));
    expect(await within(p2).findByText(/pemisahan tugas/)).toBeTruthy();
  });

  test("negatif: 403 tanpa sub-peran Verifikator → layar tanpa akses", async () => {
    render(<PanelDataPerusahaan csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
  });
});

describe("tetapkan Super Admin HR", () => {
  const berkas = (jenis = "application/pdf") => new File([new Uint8Array(100)], "bukti.pdf", { type: jenis });

  test("cari NIB → pilih perusahaan → pilih HR aktif → alasan + bukti → tetapkan", async () => {
    const tetapkan = vi.fn(() => ok({ assignment_id: "a", corporate_member_id: HR, assigned_at: "2027-03-01T02:00:00Z" }));
    render(<PanelDataPerusahaan csrfToken="csrf" klien={klienUji({ tetapkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tetapkan Super Admin HR" }));
    const cari = screen.getByRole("form", { name: "Cari perusahaan" });
    fireEvent.change(within(cari).getByLabelText("NIB perusahaan"), { target: { value: "123" } });
    fireEvent.click(within(cari).getByRole("button", { name: "Cari perusahaan" }));
    expect(await within(cari).findByText("NIB terdiri dari 13 angka.")).toBeTruthy();
    fireEvent.change(within(cari).getByLabelText("NIB perusahaan"), { target: { value: "9120000000001" } });
    fireEvent.click(within(cari).getByRole("button", { name: "Cari perusahaan" }));
    fireEvent.click(await screen.findByRole("button", { name: /Pilih\s*PT Sintetis Sejahtera/ }));
    const form = await screen.findByRole("form", { name: "Tetapkan Super Admin HR" });
    expect(within(form).getByText(/masih punya 1 Super Admin HR aktif/)).toBeTruthy();
    // Super Admin dan akun nonaktif tidak dapat dipilih.
    expect(within(form).getByLabelText<HTMLInputElement>("Budi Admin").disabled).toBe(true);
    expect(within(form).getByLabelText<HTMLInputElement>("Tono").disabled).toBe(true);
    fireEvent.click(within(form).getByRole("button", { name: "Tetapkan sebagai Super Admin HR" }));
    expect(await within(form).findByText("Pilih HR yang akan ditetapkan.")).toBeTruthy();
    expect(tetapkan).not.toHaveBeenCalled();
    fireEvent.click(within(form).getByLabelText("Sari HR"));
    fireEvent.change(within(form).getByLabelText("Alasan penetapan"), { target: { value: "super_admin_unreachable" } });
    const f = berkas();
    fireEvent.change(within(form).getByLabelText("Bukti kewenangan"), { target: { files: [f] } });
    fireEvent.click(within(form).getByRole("button", { name: "Tetapkan sebagai Super Admin HR" }));
    expect(await screen.findByText(/Super Admin HR Sari HR ditetapkan/)).toBeTruthy();
    expect(tetapkan).toHaveBeenCalledWith(PT, HR, "super_admin_unreachable", f);
  });

  test("negatif: bukti jenis salah ditolak di klien; 409 3117 dari server tampil", async () => {
    const tetapkan = vi.fn(() => gagal(409, RC.pemulihanPemisahanTugas));
    render(<PanelDataPerusahaan csrfToken="csrf" klien={klienUji({ tetapkan })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tetapkan Super Admin HR" }));
    const cari = screen.getByRole("form", { name: "Cari perusahaan" });
    fireEvent.change(within(cari).getByLabelText("NIB perusahaan"), { target: { value: "9120000000001" } });
    fireEvent.click(within(cari).getByRole("button", { name: "Cari perusahaan" }));
    fireEvent.click(await screen.findByRole("button", { name: /Pilih\s*PT Sintetis Sejahtera/ }));
    const form = await screen.findByRole("form", { name: "Tetapkan Super Admin HR" });
    fireEvent.click(within(form).getByLabelText("Sari HR"));
    fireEvent.change(within(form).getByLabelText("Alasan penetapan"), { target: { value: "no_active_super_admin" } });
    fireEvent.change(within(form).getByLabelText("Bukti kewenangan"), { target: { files: [berkas("image/gif")] } });
    fireEvent.click(within(form).getByRole("button", { name: "Tetapkan sebagai Super Admin HR" }));
    expect(await within(form).findByText(/Jenis berkas tidak didukung/)).toBeTruthy();
    expect(tetapkan).not.toHaveBeenCalled();
    fireEvent.change(within(form).getByLabelText("Bukti kewenangan"), { target: { files: [berkas()] } });
    fireEvent.click(within(form).getByRole("button", { name: "Tetapkan sebagai Super Admin HR" }));
    expect(await screen.findByText(/pemisahan tugas/)).toBeTruthy();
  });

  test("perusahaan tidak ditemukan", async () => {
    render(<PanelDataPerusahaan csrfToken="csrf" klien={klienUji({ cariPerusahaan: () => ok([]) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Tetapkan Super Admin HR" }));
    const cari = screen.getByRole("form", { name: "Cari perusahaan" });
    fireEvent.change(within(cari).getByLabelText("NIB perusahaan"), { target: { value: "9120000000001" } });
    fireEvent.click(within(cari).getByRole("button", { name: "Cari perusahaan" }));
    expect(await screen.findByText("Perusahaan tidak ditemukan")).toBeTruthy();
  });
});

describe("klien", () => {
  const json = (status: number, badan: unknown) =>
    Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

  test("tetapkan: slot bukti → unggah tanpa cookie → penetapan dengan ID slot; CSRF di setiap panggilan BFF", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const p = new URL(r.url).pathname;
      dipanggil.push(`${r.method} ${p} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      if (p.endsWith("evidence-upload-slots")) {
        return json(201, amplop({ upload_slot_id: "slot-9", method: "post", url: "https://storage.invalid/u", fields: [], headers: [], expires_at: "2027-03-01T02:00:00Z", max_size_bytes: 10 }));
      }
      expect(await r.clone().json()).toEqual({ corporate_member_id: HR, reason_code: "super_admin_unreachable", upload_slot_id: "slot-9" });
      return json(201, amplop({ assignment_id: "a", corporate_member_id: HR, assigned_at: "2027-03-01T02:00:00Z" }));
    });
    const unggah = vi.fn((_u: string | URL | Request, init?: RequestInit) => {
      expect(init?.credentials).toBe("omit");
      return Promise.resolve(new Response(null, { status: 204 }));
    });
    const h = await buatKlienDataPerusahaan("c", {
      fetch: f as unknown as typeof fetch,
      fetchUnggah: unggah as unknown as typeof fetch,
      basis: "http://bff.invalid/bff",
    }).tetapkan(PT, HR, "super_admin_unreachable", new File(["x"], "b.pdf", { type: "application/pdf" }));
    expect(h.ok).toBe(true);
    expect(dipanggil).toEqual([
      "POST /bff/backoffice/v1/corporate-super-admin-evidence-upload-slots csrf=c",
      `POST /bff/backoffice/v1/corporate-clients/${PT}/super-admin-assignments csrf=c`,
    ]);
  });

  test("galat: kode 3116/3117/3005 dan status dipetakan ke teks, bukan isi respons", () => {
    expect(galatDataPerusahaan(409, amplopGalat(RC.nibDipakaiAktif)).pesan).toContain("NIB baru sudah dipakai");
    expect(galatDataPerusahaan(409, amplopGalat(RC.konflikStatus)).pesan).toContain("sudah diputuskan");
    expect(galatDataPerusahaan(409, amplopGalat(RC.pemulihanPemisahanTugas)).pesan).toContain("pemisahan tugas");
    expect(galatDataPerusahaan(500, {}).pesan).toBe("Permintaan gagal. Coba lagi.");
  });

  test("antrean memanggil jalur dan membaca halaman", async () => {
    const f = vi.fn((r: Request) => {
      expect(new URL(r.url).pathname).toBe("/bff/backoffice/v1/corporate-legal-change-requests");
      return json(200, amplop({ items: [item()], next_cursor: null, has_more: false }));
    });
    const h = await buatKlienDataPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" }).antrean();
    await waitFor(() => {
      expect(h.ok && h.data.items.length).toBe(1);
    });
  });
});

// trace: TD-2501 (panel detail di bawah tabel di ponsel: digulir ke layar dan fokus ke judul)
describe("panel detail di ponsel", () => {
  test("Buka di ponsel: panel Detail pengajuan digulir ke layar dan fokus pindah ke judulnya; desktop tidak", async () => {
    const ponsel = pasangLayar({ ponsel: true });
    try {
      const panel = await bukaPanel(klienUji());
      await waitFor(() => { expect(ponsel.gulir).toHaveBeenCalledTimes(1); });
      expect(ponsel.gulir.mock.contexts[0]).toBe(panel);
      expect(document.activeElement).toBe(within(panel).getByRole("heading", { level: 2 }));
    } finally {
      ponsel.pulihkan();
    }
    cleanup();
    const desktop = pasangLayar({ ponsel: false });
    try {
      const panel = await bukaPanel(klienUji());
      await within(panel).findByRole("heading", { level: 2 });
      expect(desktop.gulir).not.toHaveBeenCalled();
      expect(panel.contains(document.activeElement)).toBe(false);
    } finally {
      desktop.pulihkan();
    }
  });
});
