import { RC } from "@rs/api-client";
import { amplop, amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { buatKlienDaftarPerusahaan, galatDaftarPerusahaan, galatUbahStatus, type KlienDaftarPerusahaan } from "../../lib/daftar-perusahaan/klien.ts";
import {
  labelJumlahHr,
  labelPerubahan,
  nadaStatus,
  periksaAlasan,
  teksKosong,
  type DaftarHr,
  type RiwayatStatus,
  type RingkasanPerusahaan,
  type Saringan,
} from "../../lib/daftar-perusahaan/model.ts";
import { DaftarPerusahaan } from "./DaftarPerusahaan.tsx";
import { pasangLayar } from "../fokus-panel-uji.ts";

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
const ID2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const ID3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";

const perusahaan = (o: Partial<RingkasanPerusahaan> = {}): RingkasanPerusahaan => ({
  corporate_client_id: ID,
  legal_name: "PT Sinar Contoh Nusantara",
  nib_masked: "************0001",
  status: "active",
  origin: "self_registered",
  submitted_at: "2026-11-18T03:00:00Z",
  created_at: "2026-11-18T01:00:00Z",
  hr_member_count: 2,
  ...o,
});

const daftarHr = (o: Partial<DaftarHr> = {}): DaftarHr => ({
  company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status: "active" },
  active_super_admins: 1,
  members: [
    { corporate_member_id: "m1", display_name: "Sari Datauji", email_masked: "s***@contoh.co.id", role: "super_admin", account_active: true },
    { corporate_member_id: "m2", display_name: "b***@contoh.co.id", email_masked: "b***@contoh.co.id", role: "hr", account_active: false },
  ],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode = "2003") => Promise.resolve(galatDaftarPerusahaan(status, amplopGalat(kode)));
const halaman = (items: readonly RingkasanPerusahaan[], nextCursor: string | null = null) => ok({ items, hasMore: nextCursor !== null, nextCursor });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const riwayatKosong = () => ok<RiwayatStatus>({ status: "active", items: [] });
const panelKosong = () => ok({ items: [], hasMore: false, nextCursor: null });
const klien = (o: Partial<KlienDaftarPerusahaan>): KlienDaftarPerusahaan => ({
  daftar: tidakDipakai,
  daftarHr: tidakDipakai,
  riwayatStatus: riwayatKosong,
  pesanan: panelKosong,
  invoice: panelKosong,
  nonaktifkan: tidakDipakai,
  aktifkanKembali: tidakDipakai,
  ...o,
});
const riwayatSatu: RiwayatStatus = {
  status: "inactive",
  items: [{ status_change_id: "s1", from_status: "active", to_status: "inactive", reason: "Permintaan tertulis direksi", changed_at: "2026-12-11T03:15:00Z" }],
};
const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

describe("model dan klien daftar perusahaan", () => {
  test("nada status selalu bertulisan; jumlah HR; teks kosong menurut saringan", () => {
    expect((["active", "pending_verification", "rejected", "inactive"] as const).map(nadaStatus)).toEqual(["success", "info", "danger", "neutral"]);
    expect([0, 1, 3].map(labelJumlahHr)).toEqual(["Belum ada HR", "1 HR", "3 HR"]);
    expect(teksKosong({ status: "", q: "" }).judul).toBe("Belum ada perusahaan");
    expect(teksKosong({ status: "active", q: "" }).judul).toBe("Tidak ada perusahaan yang cocok");
  });

  // trace: US-1916 AC1 (daftar perusahaan lewat BFF; saringan status dan nama)
  test("daftar dan daftar HR lewat BFF dengan token CSRF; saringan kosong tidak dikirim; teks dipangkas", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      return u.pathname.endsWith("/hr-members") ? json(200, amplop(daftarHr())) : json(200, amplopDaftar([perusahaan()], { has_more: true, next_cursor: "k1" }));
    });
    const k = buatKlienDaftarPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar({ status: "", q: "  " });
    expect(h.ok && h.data).toEqual({ items: [perusahaan()], hasMore: true, nextCursor: "k1" });
    await k.daftar({ status: "inactive", q: " Sinar " }, "k1");
    const d = await k.daftarHr(ID);
    expect(d.ok && d.data.active_super_admins).toBe(1);
    expect(dipanggil).toEqual([
      "GET /bff/backoffice/v1/corporate-client-summaries?limit=20 csrf=c",
      "GET /bff/backoffice/v1/corporate-client-summaries?limit=20&status=inactive&q=Sinar&cursor=k1 csrf=c",
      `GET /bff/backoffice/v1/corporate-clients/${ID}/hr-members csrf=c`,
    ]);
  });

  // trace: US-1916 AC3 (403 sub-peran lain), coding-standards §3.5 (teks dari kode, bukan isi mentah)
  test("galat: teks dari status/kode, isi respons mentah tidak tampil; jaringan putus = 503", async () => {
    const f = vi.fn(() => json(403, amplopGalat("2003", undefined, "RAHASIA-MENTAH")));
    const k = buatKlienDaftarPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.daftar({ status: "", q: "" });
    expect(h.ok).toBe(false);
    if (!h.ok) {
      expect(h.status).toBe(403);
      expect(h.pesan).not.toContain("RAHASIA");
      expect(h.pesan).toContain("Verifikator");
    }
    const putus = buatKlienDaftarPerusahaan("c", { fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const p = await putus.daftarHr(ID);
    expect(!p.ok && p.status).toBe(503);
    expect(galatDaftarPerusahaan(403, amplopGalat(RC.csrfDitolak)).pesan).toContain("Muat ulang");
    expect(galatDaftarPerusahaan(404, null).pesan).toContain("tidak ditemukan");
  });
});

describe("layar Daftar perusahaan", () => {
  // trace: US-1916 AC1 (status verifikasi dan anggota HR; tanpa NPWP/ringkasan/hasil peserta)
  test("tabel: nama, NIB tersamar, status bertulisan, sumber, jumlah HR, waktu WIB; tanpa pelanggaran a11y", async () => {
    const { container } = render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () =>
            halaman([
              perusahaan(),
              perusahaan({ corporate_client_id: ID2, legal_name: "PT Menunggu Datauji", status: "pending_verification", hr_member_count: 1, nib_masked: "************0002" }),
              perusahaan({ corporate_client_id: ID3, legal_name: "PT Nonaktif Datauji", status: "inactive", origin: "created_by_admin", hr_member_count: 0 }),
            ]),
        })}
      />,
    );
    const tabel = await screen.findByRole("table", { name: /Daftar perusahaan/ });
    const baris = within(tabel).getAllByRole("row");
    expect(baris).toHaveLength(4);
    expect(within(tabel).getByRole("rowheader", { name: /PT Sinar Contoh Nusantara/ }).textContent).toContain("NIB ************0001");
    expect(within(tabel).getByText("Menunggu verifikasi")).toBeTruthy();
    expect(within(tabel).getByText("Nonaktif")).toBeTruthy();
    expect(within(tabel).getAllByText("Dibuat admin").length).toBeGreaterThan(0);
    expect(within(tabel).getAllByText("Belum ada HR").length).toBeGreaterThan(0);
    expect(within(tabel).getAllByText(/18 Nov 2026, 08.00 WIB/).length).toBe(3);
    expect(document.body.textContent).not.toMatch(/NPWP \d|ringkasan peserta|hasil peserta/i);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1916 AC1 (saring status dan cari nama), wireframe C13 bagian 3
  test("status langsung diterapkan; Cari menerapkan teks; Atur ulang mengosongkan; hasil kosong menurut saringan", async () => {
    const saringan: Saringan[] = [];
    const daftar = vi.fn((s: Saringan) => {
      saringan.push(s);
      return halaman(s.status === "" && s.q === "" ? [perusahaan()] : []);
    });
    render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar })} />);
    await screen.findByRole("rowheader", { name: /PT Sinar/ });
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "rejected" } });
    expect(await screen.findByText("Tidak ada perusahaan yang cocok")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Nama badan usaha atau NIB"), { target: { value: "  sinar " } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => {
      expect(saringan.at(-1)).toEqual({ status: "rejected", q: "sinar" });
    });
    fireEvent.click(screen.getByRole("button", { name: "Atur ulang" }));
    await screen.findByRole("rowheader", { name: /PT Sinar/ });
    expect(saringan.at(-1)).toEqual({ status: "", q: "" });
    expect(screen.getByLabelText<HTMLInputElement>("Nama badan usaha atau NIB").value).toBe("");
    expect(screen.getByLabelText<HTMLInputElement>("Nama badan usaha atau NIB").maxLength).toBe(100);
  });

  test("muat lebih banyak memakai cursor dan saringan yang sama", async () => {
    const panggilan: [Saringan, string | undefined][] = [];
    const daftar = vi.fn((s: Saringan, c?: string) => {
      panggilan.push([s, c]);
      return c === undefined ? halaman([perusahaan()], "k1") : halaman([perusahaan({ corporate_client_id: ID2, legal_name: "PT Kedua Datauji" })]);
    });
    render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    await screen.findByRole("rowheader", { name: /PT Kedua/ });
    expect(screen.getByRole("rowheader", { name: /PT Sinar/ })).toBeTruthy();
    expect(panggilan.at(-1)).toEqual([{ status: "", q: "" }, "k1"]);
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  // trace: US-1916 AC1 (anggota HR di panel; email tersamar; pembukaan dicatat E-05 di server)
  test("Buka: panel status, sumber, NIB tersamar, anggota HR dengan peran dan status akun; Tutup membuang data HR", async () => {
    const daftarHrFn = vi.fn(() => ok(daftarHr()));
    render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => halaman([perusahaan()]), daftarHr: daftarHrFn })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(daftarHrFn).toHaveBeenCalledWith(ID);
    const hr = await within(panel).findByRole("table", { name: /Anggota HR/ });
    expect(within(hr).getByRole("rowheader", { name: /Sari Datauji/ }).textContent).toContain("s***@contoh.co.id");
    expect(within(hr).getByText("Super Admin HR")).toBeTruthy();
    expect(within(hr).getByText("Belum aktif atau nonaktif")).toBeTruthy();
    expect(within(panel).getByText("2 HR, 1 Super Admin HR aktif. Email tampil tersamar.")).toBeTruthy();
    expect(within(panel).getByText("************0001")).toBeTruthy();
    expect(within(panel).getByText("Mendaftar sendiri")).toBeTruthy();
    expect(document.activeElement?.textContent).toBe("PT Sinar Contoh Nusantara");
    fireEvent.click(within(panel).getByRole("button", { name: "Tutup" }));
    expect(screen.queryByRole("region", { name: "Detail perusahaan" })).toBeNull();
    expect(document.body.textContent).not.toContain("Sari Datauji");
  });

  test("jawaban daftar HR perusahaan yang panelnya sudah diganti diabaikan (tidak menimpa panel perusahaan lain)", async () => {
    let lepasA: (v: Awaited<ReturnType<KlienDaftarPerusahaan["daftarHr"]>>) => void = () => undefined;
    const hrA = new Promise<Awaited<ReturnType<KlienDaftarPerusahaan["daftarHr"]>>>((r) => {
      lepasA = r;
    });
    const hrB = daftarHr({
      company: { corporate_client_id: ID2, legal_name: "PT Kedua Datauji", status: "active" },
      members: [{ corporate_member_id: "m9", display_name: "Joko Datauji", email_masked: "j***@kedua.co.id", role: "super_admin", account_active: true }],
    });
    render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () => halaman([perusahaan(), perusahaan({ corporate_client_id: ID2, legal_name: "PT Kedua Datauji" })]),
          daftarHr: (id) => (id === ID ? hrA : ok(hrB)),
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    fireEvent.click(screen.getByRole("button", { name: "Buka PT Kedua Datauji" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText("Joko Datauji")).toBeTruthy();
    lepasA({ ok: true, data: daftarHr() });
    await new Promise((r) => setTimeout(r, 0));
    expect(within(panel).queryByText("Sari Datauji")).toBeNull();
    expect(within(panel).getByRole("heading", { name: "PT Kedua Datauji" })).toBeTruthy();
  });

  test("petunjuk per status: Menunggu menaut ke Verifikasi perusahaan; Aktif tanpa Super Admin aktif menaut ke penetapan; Nonaktif menjelaskan HR ditolak", async () => {
    const { unmount } = render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () => halaman([perusahaan({ status: "pending_verification" })]),
          daftarHr: () => ok(daftarHr({ company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status: "pending_verification" }, active_super_admins: 0 })),
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    let panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(within(panel).getByRole("link", { name: "Verifikasi perusahaan" }).getAttribute("href")).toBe("/verifikasi-perusahaan");
    expect(within(panel).queryByText("Belum ada Super Admin HR aktif")).toBeNull();
    unmount();

    const r2 = render(
      <DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => halaman([perusahaan()]), daftarHr: () => ok(daftarHr({ active_super_admins: 0 })) })} />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText("Belum ada Super Admin HR aktif")).toBeTruthy();
    expect(within(panel).getByRole("link", { name: "Perubahan data perusahaan" }).getAttribute("href")).toBe("/perubahan-data-perusahaan");
    r2.unmount();

    render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () => halaman([perusahaan()]),
          // Status di panel mengikuti jawaban server terbaru (dinonaktifkan sejak daftar dimuat).
          daftarHr: () => ok(daftarHr({ company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status: "inactive" } })),
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText(/Semua akun HR perusahaan ini ditolak/)).toBeTruthy();
    expect(within(panel).getByText("Nonaktif")).toBeTruthy();
  });

  // trace: US-1916 AC3 (sub-peran tanpa hak → layar tanpa akses), KU-03 (perusahaan terhapus → 404)
  test("403 dari daftar: layar tanpa akses tanpa data; 404 daftar HR: pesan di panel tanpa tabel HR", async () => {
    const r = render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    r.unmount();

    render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => halaman([perusahaan()]), daftarHr: () => gagal(404, "3001") })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText("Anggota HR gagal dimuat")).toBeTruthy();
    expect(within(panel).getByText(/tidak ditemukan atau sudah dihapus/)).toBeTruthy();
    expect(within(panel).queryByRole("table")).toBeNull();
  });

  test("CSRF ditolak (403 kode BFF) tidak dianggap tanpa akses; galat muat tampil", async () => {
    render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.csrfDitolak) })} />);
    expect(await screen.findByText("Daftar perusahaan gagal dimuat")).toBeTruthy();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });
});

describe("penonaktifan dan pengaktifan kembali perusahaan (US-1916 AC2, TD-51)", () => {
  test("model: alasan wajib dan dibatasi 500; label riwayat", () => {
    expect(periksaAlasan("   ")).toContain("wajib");
    expect(periksaAlasan("a".repeat(501))).toContain("500");
    expect(periksaAlasan(" Permintaan tertulis ")).toBeNull();
    expect(labelPerubahan({ to_status: "inactive" })).toBe("Dinonaktifkan");
    expect(labelPerubahan({ to_status: "active" })).toBe("Diaktifkan kembali");
  });

  // trace: US-1916 AC2 (aksi lewat BFF ber-CSRF), TD-51 (3116), coding-standards §3.5 (teks dari kode)
  test("klien: jalur dan badan permintaan; galat 3005, 3116, dan 422 diterjemahkan tanpa isi mentah", async () => {
    const dipanggil: string[] = [];
    const f = vi.fn(async (r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname} ${r.method === "POST" ? await r.text() : ""} csrf=${r.headers.get("x-csrf-token") ?? "-"}`);
      if (u.pathname.endsWith("/status-changes")) return json(200, amplop(riwayatSatu));
      return json(200, amplop({ status_change_id: "s2", corporate_client_id: ID, status: "inactive", changed_at: "2026-12-11T03:15:00Z" }));
    });
    const k = buatKlienDaftarPerusahaan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const r = await k.riwayatStatus(ID);
    expect(r.ok && r.data.items[0]?.reason).toBe("Permintaan tertulis direksi");
    const n = await k.nonaktifkan(ID, "Alasan uji");
    expect(n.ok && n.data.status).toBe("inactive");
    await k.aktifkanKembali(ID, "Alasan lain");
    expect(dipanggil).toEqual([
      `GET /bff/backoffice/v1/corporate-clients/${ID}/status-changes  csrf=c`,
      `POST /bff/backoffice/v1/corporate-clients/${ID}/deactivate {"reason":"Alasan uji"} csrf=c`,
      `POST /bff/backoffice/v1/corporate-clients/${ID}/reactivate {"reason":"Alasan lain"} csrf=c`,
    ]);
    expect(galatUbahStatus(409, amplopGalat(RC.konflikStatus, undefined, "RAHASIA")).pesan).toContain("Status perusahaan sudah berubah");
    expect(galatUbahStatus(409, amplopGalat(RC.nibDipakaiAktif)).pesan).toContain("NIB perusahaan ini sudah dipakai");
    expect(galatUbahStatus(422, amplopGalat(RC.dataTidakValid)).pesan).toContain("Alasan tidak dapat disimpan");
    // 422 daftar tetap pesan saringan.
    expect(galatDaftarPerusahaan(422, amplopGalat(RC.dataTidakValid)).pesan).toContain("Saringan");
  });

  // trace: US-1916 AC2 (Verifikator menonaktifkan dengan alasan; status berubah di panel dan daftar; riwayat tampil)
  test("Aktif: alasan kosong ditolak di layar; alasan terisi menonaktifkan, status dan riwayat diperbarui; tanpa pelanggaran a11y", async () => {
    let riwayatSekarang: RiwayatStatus = { status: "active", items: [] };
    const nonaktifkan = vi.fn((id: string) => {
      riwayatSekarang = riwayatSatu;
      return ok({ status_change_id: "s1", corporate_client_id: id, status: "inactive" as const, changed_at: "2026-12-11T03:15:00Z" });
    });
    const { container } = render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () => halaman([perusahaan()]),
          daftarHr: () => ok(daftarHr()),
          riwayatStatus: () => ok(riwayatSekarang),
          nonaktifkan,
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    await within(panel).findByRole("table", { name: /Anggota HR/ });
    expect(within(panel).queryByRole("button", { name: "Aktifkan kembali" })).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "Nonaktifkan perusahaan" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Nonaktifkan PT Sinar Contoh Nusantara?" });
    expect(within(dialog).getByText(/Pesanan dan tagihan berjalan tidak dibatalkan/)).toBeTruthy();
    expect(await pelanggaranA11y(dialog)).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan" }));
    expect(await within(dialog).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(nonaktifkan).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "  Permintaan tertulis direksi  " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Nonaktifkan" }));
    expect(await screen.findByText(/Perusahaan dinonaktifkan. Semua HR perusahaan ini kini ditolak/)).toBeTruthy();
    expect(nonaktifkan).toHaveBeenCalledWith(ID, "Permintaan tertulis direksi");
    expect(screen.queryByRole("alertdialog")).toBeNull();
    const tabel = screen.getByRole("table", { name: /Daftar perusahaan/ });
    expect(within(tabel).getByText("Nonaktif")).toBeTruthy();
    const riwayat = await within(panel).findByRole("list", { name: "Riwayat status PT Sinar Contoh Nusantara" });
    expect(within(riwayat).getByText("Dinonaktifkan")).toBeTruthy();
    expect(within(riwayat).getByText("Permintaan tertulis direksi")).toBeTruthy();
    expect(within(panel).getByRole("button", { name: "Aktifkan kembali" })).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Nonaktifkan perusahaan" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: TD-51 ([USER] Q22 = A: NIB dipakai perusahaan Aktif lain → ditolak, status tetap)
  test("Nonaktif: pengaktifan kembali yang ditolak 3116 tampil di dialog; status dan daftar tidak berubah", async () => {
    const aktifkanKembali = vi.fn(() => Promise.resolve(galatUbahStatus(409, amplopGalat(RC.nibDipakaiAktif))));
    render(
      <DaftarPerusahaan
        csrfToken="c"
        klien={klien({
          daftar: () => halaman([perusahaan({ status: "inactive" })]),
          daftarHr: () => ok(daftarHr({ company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status: "inactive" } })),
          riwayatStatus: () => ok(riwayatSatu),
          aktifkanKembali,
        })}
      />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
    const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
    expect(await within(panel).findByText("Permintaan tertulis direksi")).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Aktifkan kembali" }));
    const dialog = await screen.findByRole("dialog", { name: "Aktifkan kembali PT Sinar Contoh Nusantara?" });
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "Salah pilih" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Aktifkan kembali" }));
    expect(await within(dialog).findByText(/NIB perusahaan ini sudah dipakai perusahaan Aktif lain/)).toBeTruthy();
    expect(aktifkanKembali).toHaveBeenCalledWith(ID, "Salah pilih");
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(screen.getByRole("table", { name: /Daftar perusahaan/ })).getByText("Nonaktif")).toBeTruthy();
    expect(screen.queryByText("Status tersimpan")).toBeNull();
  });

  test("Menunggu verifikasi dan Ditolak: tanpa tombol ubah status", async () => {
    for (const status of ["pending_verification", "rejected"] as const) {
      const r = render(
        <DaftarPerusahaan
          csrfToken="c"
          klien={klien({
            daftar: () => halaman([perusahaan({ status })]),
            daftarHr: () => ok(daftarHr({ company: { corporate_client_id: ID, legal_name: "PT Sinar Contoh Nusantara", status } })),
          })}
        />,
      );
      fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
      const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
      expect(await within(panel).findByText(/diubah lewat Verifikasi perusahaan/)).toBeTruthy();
      expect(within(panel).queryByRole("button", { name: "Nonaktifkan perusahaan" })).toBeNull();
      expect(within(panel).queryByRole("button", { name: "Aktifkan kembali" })).toBeNull();
      r.unmount();
    }
  });
});

// trace: TD-2620 (standar TD-2501: panel detail di bawah tabel di ponsel digulir ke layar dan fokus ke judul)
describe("panel Detail perusahaan di ponsel", () => {
  test("Buka di ponsel: panel digulir ke layar sekali dan fokus pindah ke nama perusahaan; daftar HR yang tiba tidak menggulir ulang", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => halaman([perusahaan()]), daftarHr: () => ok(daftarHr()) })} />);
      fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
      const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
      await waitFor(() => { expect(gulir).toHaveBeenCalledTimes(1); });
      expect(gulir.mock.contexts[0]).toBe(panel);
      expect(document.activeElement).toBe(within(panel).getByRole("heading", { level: 2, name: "PT Sinar Contoh Nusantara" }));
      await waitFor(() => { expect(within(panel).queryByLabelText("Memuat anggota HR")).toBeNull(); });
      expect(gulir).toHaveBeenCalledTimes(1);
    } finally {
      pulihkan();
    }
  });

  test("negatif: desktop (panel di samping tabel) tidak digulir; fokus tetap ke judul panel seperti sebelumnya", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: false });
    try {
      render(<DaftarPerusahaan csrfToken="c" klien={klien({ daftar: () => halaman([perusahaan()]), daftarHr: () => ok(daftarHr()) })} />);
      fireEvent.click(await screen.findByRole("button", { name: "Buka PT Sinar Contoh Nusantara" }));
      const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
      await waitFor(() => { expect(document.activeElement).toBe(within(panel).getByRole("heading", { level: 2 })); });
      expect(gulir).not.toHaveBeenCalled();
    } finally {
      pulihkan();
    }
  });
});
