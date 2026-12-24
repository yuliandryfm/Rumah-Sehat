import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import type React from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  PESAN_GRUP_SUDAH_DIUBAH,
  PESAN_NAMA_DUPLIKAT,
  galatGrup,
  type GagalGrup,
  type Grup,
  type HalamanApi,
  type KlienGrup,
} from "../../lib/grup/klien.ts";
import { PESAN_NAMA_GRUP } from "../../lib/grup/model.ts";
import { PESAN_ISIAN } from "../../lib/peserta/model.ts";
import type { DetailPeserta as Detail, KlienPeserta, RingkasanPeserta } from "../../lib/peserta/klien.ts";
import { DaftarGrup } from "./DaftarGrup.tsx";
import { DaftarPeserta } from "./DaftarPeserta.tsx";
import { DetailGrup } from "./DetailGrup.tsx";
import { DetailPeserta } from "./DetailPeserta.tsx";
import { PilihGrup } from "./PilihGrup.tsx";
import type { SemuaGrup } from "./useSemuaGrup.ts";
import { TabPeserta } from "./TabPeserta.tsx";
import { TambahPeserta } from "./TambahPeserta.tsx";
import { PenyediaJejak, JejakHalaman } from "../JejakHalaman.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/peserta/grup/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b" }));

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

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

/** Teks sel tanpa ringkasan ponsel (KEPUTUSAN-2220: CSS menampilkan sel lebar ATAU ringkasan, tidak keduanya). */
const teksLebar = (el: Element): string => {
  const salin = el.cloneNode(true) as Element;
  for (const r of salin.querySelectorAll(".rs-ringkas-ponsel")) r.remove();
  return salin.textContent;
};
/** Pasangan label=isi ringkasan ponsel di satu baris (TD-1140). */
const ringkasPonsel = (baris: Element): string[] =>
  [...baris.querySelectorAll(".rs-ringkas-ponsel > div")].map((d) => `${d.querySelector("dt")?.textContent ?? ""}=${d.querySelector("dd")?.textContent ?? ""}`);

const GID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const GID2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a3c";
const P1 = "0193a1b2-c3d4-7e5f-8a6b-000000000001";
const P2 = "0193a1b2-c3d4-7e5f-8a6b-000000000002";
const P3 = "0193a1b2-c3d4-7e5f-8a6b-000000000003";

const grup = (o: Partial<Grup> = {}): Grup => ({
  corporate_participant_group_id: GID,
  name: "Manajemen",
  member_count: 3,
  version: 2,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T04:00:00Z",
  ...o,
});
const peserta = (o: Partial<RingkasanPeserta> = {}): RingkasanPeserta => ({
  corporate_participant_id: P1,
  full_name: "Budi Santoso",
  email_masked: "b***@contoh.co.id",
  phone_masked: "****7788",
  employee_number: "KRY-001",
  groups: [{ corporate_participant_group_id: GID, name: "Manajemen" }],
  ...o,
});
const detailPeserta = (o: Partial<Detail> = {}): Detail => ({
  corporate_participant_id: P1,
  full_name: "Budi Santoso",
  email: "budi.santoso@contoh.co.id",
  phone: "+6281234567788",
  birth_date: "1990-05-17",
  employee_number: "KRY-001",
  nik_last4: null,
  active_order_count: 0,
  version: 2,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T04:00:00Z",
  groups: [],
  ...o,
});
const halaman = <T,>(items: readonly T[], nextCursor: string | null = null): HalamanApi<T> => ({ items, hasMore: nextCursor !== null, nextCursor });
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode: string, isian: Record<string, string> = {}): Promise<GagalGrup> =>
  Promise.resolve(
    galatGrup(
      status,
      amplopGalat(
        kode,
        Object.entries(isian).map(([field, message]) => ({ field, code: "x", message })),
      ),
    ),
  );
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klienGrup = (o: Partial<KlienGrup>): KlienGrup => ({
  daftar: () => ok(halaman<Grup>([])),
  detail: tidakDipakai,
  buat: tidakDipakai,
  gantiNama: tidakDipakai,
  hapus: tidakDipakai,
  anggota: tidakDipakai,
  tambahAnggota: tidakDipakai,
  keluarkanAnggota: tidakDipakai,
  ...o,
});
const klienPeserta = (o: Partial<KlienPeserta>): KlienPeserta => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  tambah: tidakDipakai,
  ubah: tidakDipakai,
  hapus: tidakDipakai,
  ...o,
});
const ubahMembers = (n: number, total: number) => ok({ corporate_participant_group_id: GID, changed_count: n, member_count: total });

describe("TabPeserta", () => {
  test("dua tab, tab aktif aria-current=page, tanpa menu samping baru", () => {
    render(<TabPeserta aktif="grup" />);
    const nav = screen.getByRole("navigation", { name: "Bagian Peserta" });
    expect(within(nav).getByRole("link", { name: "Grup" }).getAttribute("aria-current")).toBe("page");
    expect(within(nav).getByRole("link", { name: "Grup" }).getAttribute("href")).toBe("/peserta/grup");
    const lain = within(nav).getByRole("link", { name: "Semua peserta" });
    expect(lain.getAttribute("href")).toBe("/peserta");
    expect(lain.hasAttribute("aria-current")).toBe(false);
  });
});

describe("DaftarGrup (US-1919 AC1-AC3)", () => {
  test("tabel nama, jumlah anggota, terakhir diubah (WIB); baris dapat diklik ke detail; tanpa pelanggaran a11y", async () => {
    const { container } = render(
      <DaftarGrup csrfToken="c" klien={klienGrup({ daftar: () => ok(halaman([grup(), grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang", member_count: 0 })])) })} />,
      dalamMain,
    );
    const tabel = await screen.findByRole("table", { name: "Grup peserta perusahaan Anda, urut nama" });
    expect(within(tabel).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Nama grup", "Anggota", "Terakhir diubah", "Buka detail"]);
    const baris = within(tabel).getAllByRole("row").slice(1);
    expect(baris.map((b) => within(b).getAllByRole("cell").map(teksLebar))).toEqual([
      ["Manajemen", "3 peserta", "7 Des 2026, 11.00 WIB", ""],
      ["Gudang Cikarang", "0 peserta", "7 Des 2026, 11.00 WIB", ""],
    ]);
    // Ponsel (TD-1140): Anggota dan Terakhir diubah disembunyikan (rs-kol-lebar), tampil berlabel di bawah nama grup.
    expect(within(tabel).getAllByRole("columnheader").filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Nama grup", "Buka detail"]);
    expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
    expect(baris.map(ringkasPonsel)).toEqual([
      ["Anggota=3 peserta", "Terakhir diubah=7 Des 2026, 11.00 WIB"],
      ["Anggota=0 peserta", "Terakhir diubah=7 Des 2026, 11.00 WIB"],
    ]);
    expect(within(tabel).getByRole("link", { name: "Manajemen" }).getAttribute("href")).toBe(`/peserta/grup/${GID}`);
    expect(screen.getAllByRole("heading", { level: 1 }).map((h) => h.textContent)).toEqual(["Peserta"]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("kosong: 'Belum ada grup' dengan satu tombol 'Buat grup'", async () => {
    const { container } = render(<DaftarGrup csrfToken="c" klien={klienGrup({ daftar: () => ok(halaman<Grup>([])) })} />, dalamMain);
    expect(await screen.findByRole("heading", { name: "Belum ada grup" })).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Buat grup" })).toHaveLength(1);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("buat: nama kosong ditolak di layar; 3128 tampil di isian; berhasil mengarahkan ke detail grup baru dengan ID klien", async () => {
    const buat = vi
      .fn()
      .mockImplementationOnce(() => gagal(409, RC.grupNamaDuplikat, { name: "dup" }))
      .mockImplementationOnce((id: string, nama: string) => ok(grup({ corporate_participant_group_id: id, name: nama })));
    const arahkan = vi.fn();
    render(<DaftarGrup csrfToken="c" buatId={() => GID2} arahkan={arahkan} klien={klienGrup({ buat })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Buat grup" }));
    const dialog = screen.getByRole("dialog", { name: "Buat grup" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Buat grup" }));
    expect(within(dialog).getByText(PESAN_NAMA_GRUP.wajib)).toBeTruthy();
    expect(buat).not.toHaveBeenCalled();

    fireEvent.change(within(dialog).getByLabelText("Nama grup"), { target: { value: " Manajemen " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Buat grup" }));
    await waitFor(() => {
      expect(within(dialog).getByText("dup")).toBeTruthy();
    });
    expect(buat).toHaveBeenCalledWith(GID2, "Manajemen");
    expect(within(dialog).getByLabelText("Nama grup").getAttribute("aria-invalid")).toBe("true");

    fireEvent.change(within(dialog).getByLabelText("Nama grup"), { target: { value: "Kantor Pusat Jakarta" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Buat grup" }));
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith(`/peserta/grup/${GID2}`);
    });
  });

  test("403 perusahaan belum Aktif tampil sebagai layar akses; 'Muat lebih banyak' menambah grup", async () => {
    const { unmount } = render(<DaftarGrup csrfToken="c" klien={klienGrup({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { name: "Menu ini belum dapat dipakai" })).toBeTruthy();
    unmount();
    const daftar = vi
      .fn()
      .mockImplementationOnce(() => ok(halaman([grup()], "c2")))
      .mockImplementationOnce(() => ok(halaman([grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang" })])));
    render(<DaftarGrup csrfToken="c" klien={klienGrup({ daftar })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByRole("link", { name: "Gudang Cikarang" })).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith({ cursor: "c2" });
  });
});

const anggotaFn = (items: readonly RingkasanPeserta[]) => vi.fn(() => ok(halaman(items)));

function renderDetail(o: { api?: Partial<KlienGrup>; pes?: Partial<KlienPeserta>; arahkan?: (u: string) => void } = {}) {
  const anggota = anggotaFn([
      peserta(),
      peserta({ corporate_participant_id: P2, full_name: "Dewi Lestari", employee_number: null, groups: [{ corporate_participant_group_id: GID, name: "Manajemen" }, { corporate_participant_group_id: GID2, name: "Keuangan dan Akuntansi" }] }),
    peserta({ corporate_participant_id: P3, full_name: "Hendra Gunawan", email_masked: null, phone_masked: null }),
  ]);
  const api = klienGrup({ detail: () => ok(grup()), anggota, ...o.api });
  const hasil = render(
    <PenyediaJejak>
      <JejakHalaman />
      <DetailGrup csrfToken="c" id={GID} klien={api} klienPeserta={klienPeserta(o.pes ?? {})} {...(o.arahkan === undefined ? {} : { arahkan: o.arahkan })} jedaCari={0} />
    </PenyediaJejak>,
    dalamMain,
  );
  return { ...hasil, api, anggota };
}

describe("DetailGrup (US-1919 AC4-AC9)", () => {
  test("anggota: nama tautan ke detail peserta, kolom 'Juga di grup' tanpa grup ini, jejak Peserta > Grup > nama; tanpa pelanggaran a11y", async () => {
    const { container } = renderDetail();
    const tabel = await screen.findByRole("table", { name: "Anggota grup Manajemen, urut nama" });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Manajemen");
    expect(screen.getByText(/3 anggota · Terakhir diubah 7 Des 2026, 11.00 WIB/)).toBeTruthy();
    const baris = within(tabel).getAllByRole("row").slice(1);
    expect(baris).toHaveLength(3);
    expect(within(tabel).getByRole("link", { name: "Dewi Lestari" }).getAttribute("href")).toBe(`/peserta/${P2}`);
    // Baris dengan kotak centang tidak dapat diklik seluruhnya.
    for (const b of baris) expect(b.className).not.toContain("rs-dt__baris-klik");
    const kedua = baris.find((b) => b.textContent.includes("Dewi Lestari"));
    if (kedua === undefined) throw new Error("baris Dewi Lestari tidak ada");
    // Sel "Juga di grup" (desktop) dan ringkasan ponsel di bawah nama (TD-1140); CSS menampilkan salah satunya.
    expect(within(kedua).getAllByText("Keuangan dan Akuntansi")).toHaveLength(2);
    expect(within(kedua).getByRole("list", { name: "Grup lain" }).closest("td")?.classList.contains("rs-kol-lebar")).toBe(true);
    expect(ringkasPonsel(kedua).map((r) => r.split("=")[0])).toEqual(["Email", "Nomor HP", "Juga di grup"]);
    expect(ringkasPonsel(kedua)[2]).toBe("Juga di grup=Keuangan dan Akuntansi");
    expect(within(tabel).getAllByRole("columnheader").filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["", "Nama"]);
    expect(within(kedua).queryByText("Manajemen")).toBeNull();
    const jejak = screen.getByRole("navigation", { name: "Lokasi halaman" });
    expect(within(jejak).getByRole("link", { name: "Peserta" }).getAttribute("href")).toBe("/peserta");
    expect(within(jejak).getByRole("link", { name: "Grup" }).getAttribute("href")).toBe("/peserta/grup");
    // Jejak diperbarui pada render sesudah tabel; tunggu agar tidak bergantung urutan render.
    expect((await within(jejak).findByText("Manajemen")).getAttribute("aria-current")).toBe("page");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("pilih anggota memunculkan bilah; keluarkan meminta konfirmasi lalu memanggil API dengan ID terpilih dan memuat ulang", async () => {
    const keluarkanAnggota = vi.fn(() => ubahMembers(2, 1));
    const { anggota } = renderDetail({ api: { keluarkanAnggota } });
    await screen.findByRole("table");
    expect(screen.queryByText(/anggota dipilih/)).toBeNull();
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih Budi Santoso" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih Dewi Lestari" }));
    expect(screen.getByText("2 anggota dipilih")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Keluarkan dari grup" }));
    const dialog = screen.getByRole("alertdialog", { name: "Keluarkan 2 anggota dari Manajemen?" });
    expect(within(dialog).getByText(/tetap ada di daftar Peserta dan di grup lain/)).toBeTruthy();
    expect(keluarkanAnggota).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Keluarkan 2 anggota" }));
    await waitFor(() => {
      expect(keluarkanAnggota).toHaveBeenCalledWith(GID, [P1, P2]);
    });
    expect(await screen.findByText(/2 anggota dikeluarkan dari grup/)).toBeTruthy();
    expect(screen.queryByText(/anggota dipilih/)).toBeNull();
    expect(anggota.mock.calls.length).toBeGreaterThan(1);
  });

  test("pilih semua di halaman; batal pilih", async () => {
    renderDetail();
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih semua anggota di halaman ini" }));
    expect(screen.getByText("3 anggota dipilih")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Batal pilih" }));
    expect(screen.queryByText(/anggota dipilih/)).toBeNull();
  });

  test("ganti nama: 3128 di isian; 3129 = peringatan, Simpan nonaktif, Muat ulang memuat detail terbaru", async () => {
    const gantiNama = vi
      .fn()
      .mockImplementationOnce(() => gagal(409, RC.grupNamaDuplikat))
      .mockImplementationOnce(() => gagal(409, RC.grupSudahDiubah));
    const detail = vi.fn().mockImplementationOnce(() => ok(grup())).mockImplementation(() => ok(grup({ name: "Manajemen Pusat", version: 3 })));
    renderDetail({ api: { gantiNama, detail } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Ganti nama" }));
    const dialog = screen.getByRole("dialog", { name: "Ganti nama grup" });
    const isian = within(dialog).getByLabelText<HTMLInputElement>("Nama grup");
    expect(isian.value).toBe("Manajemen");
    fireEvent.change(isian, { target: { value: "Gudang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan" }));
    await waitFor(() => {
      expect(within(dialog).getByText(PESAN_NAMA_DUPLIKAT)).toBeTruthy();
    });
    expect(gantiNama).toHaveBeenCalledWith(GID, 2, "Gudang");
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan" }));
    await waitFor(() => {
      expect(within(dialog).getByText(PESAN_GRUP_SUDAH_DIUBAH)).toBeTruthy();
    });
    expect(within(dialog).getByRole("button", { name: "Simpan" }).hasAttribute("disabled")).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Muat ulang" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Manajemen Pusat");
  });

  test("ganti nama berhasil memperbarui judul", async () => {
    const gantiNama = vi.fn((_id: string, _v: number, nama: string) => ok(grup({ name: nama, version: 3 })));
    renderDetail({ api: { gantiNama } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Ganti nama" }));
    const dialog = screen.getByRole("dialog", { name: "Ganti nama grup" });
    fireEvent.change(within(dialog).getByLabelText("Nama grup"), { target: { value: "Direksi" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan" }));
    await waitFor(() => {
      expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Direksi");
    });
    expect(screen.getByText("Nama grup disimpan.")).toBeTruthy();
  });

  test("hapus: alasan wajib; menyebut jumlah anggota dan peserta tidak terhapus; berhasil mengarahkan ke daftar dengan pemberitahuan", async () => {
    const hapus = vi.fn(() => ok({ corporate_participant_group_id: GID, deleted_at: "2026-12-07T05:00:00Z" }));
    const arahkan = vi.fn();
    renderDetail({ api: { hapus }, arahkan });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Hapus grup" }));
    const dialog = screen.getByRole("alertdialog", { name: "Hapus grup Manajemen?" });
    expect(within(dialog).getByText(/3 anggotanya tidak ikut terhapus/)).toBeTruthy();
    expect(within(dialog).queryByText(/pesanan aktif/i)).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus grup" }));
    expect(within(dialog).getByText(PESAN_ISIAN.alasanWajib)).toBeTruthy();
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText(/Alasan penghapusan/), { target: { value: " Grup digabung " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus grup" }));
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/peserta/grup?dihapus=1");
    });
    expect(hapus).toHaveBeenCalledWith(GID, "Grup digabung");
  });

  test("negatif isolasi: grup perusahaan lain (404) tampil sebagai 'Data tidak ditemukan' tanpa menyebut sebabnya", async () => {
    const { container } = renderDetail({ api: { detail: () => gagal(404, RC.tidakDitemukan), anggota: () => gagal(404, RC.tidakDitemukan) } });
    expect(await screen.findByRole("heading", { name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.queryByRole("button", { name: "Hapus grup" })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("negatif: 404 saat menghapus (grup sudah dihapus HR lain) = 'Data tidak ditemukan'", async () => {
    renderDetail({ api: { hapus: () => gagal(404, RC.tidakDitemukan) } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Hapus grup" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText(/Alasan penghapusan/), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus grup" }));
    expect(await screen.findByRole("heading", { name: "Data tidak ditemukan" })).toBeTruthy();
  });

  test("grup kosong: keadaan kosong dengan 'Tambah anggota'", async () => {
    const { container } = renderDetail({ api: { detail: () => ok(grup({ member_count: 0 })), anggota: anggotaFn([]) } });
    expect(await screen.findByRole("heading", { name: "Grup ini belum punya anggota" })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("tambah anggota: 'Sudah di grup ini' dari field groups peserta dan tidak dapat dipilih; mengirim ID terpilih", async () => {
    const tambahAnggota = vi.fn(() => ubahMembers(2, 5));
    const daftar = vi.fn(() =>
      ok(
        halaman([
          peserta(), // sudah di grup ini
          peserta({ corporate_participant_id: P2, full_name: "Dewi Lestari", groups: [{ corporate_participant_group_id: GID2, name: "Keuangan dan Akuntansi" }] }),
          peserta({ corporate_participant_id: P3, full_name: "Hendra Gunawan", groups: [] }),
        ]),
      ),
    );
    renderDetail({ api: { tambahAnggota }, pes: { daftar } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Tambah anggota" }));
    const dialog = screen.getByRole("dialog", { name: "Tambah anggota ke Manajemen" });
    const budi = await within(dialog).findByRole("checkbox", { name: /Budi Santoso/ });
    expect((budi as HTMLInputElement).disabled).toBe(true);
    expect((budi as HTMLInputElement).checked).toBe(true);
    expect(within(dialog).getByText("Sudah di grup ini")).toBeTruthy();
    expect(within(dialog).getByRole("button", { name: "Tambahkan peserta" }).hasAttribute("disabled")).toBe(true);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Dewi Lestari/ }));
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Hendra Gunawan/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Tambahkan 2 peserta" }));
    await waitFor(() => {
      expect(tambahAnggota).toHaveBeenCalledWith(GID, [P2, P3]);
    });
    expect(await screen.findByText("2 peserta ditambahkan ke grup.")).toBeTruthy();
  });

  test("negatif: peserta terpilih sudah dihapus (404) = galat di dalam dialog dan kandidat dimuat ulang; halaman grup tidak berubah jadi 'Data tidak ditemukan'", async () => {
    const tambahAnggota = vi.fn(() => gagal(404, RC.tidakDitemukan));
    const daftar = vi.fn(() => ok(halaman([peserta({ corporate_participant_id: P3, full_name: "Hendra Gunawan", groups: [] })])));
    renderDetail({ api: { tambahAnggota }, pes: { daftar } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Tambah anggota" }));
    const dialog = screen.getByRole("dialog");
    fireEvent.click(await within(dialog).findByRole("checkbox", { name: /Hendra Gunawan/ }));
    const panggilanAwal = daftar.mock.calls.length;
    fireEvent.click(within(dialog).getByRole("button", { name: "Tambahkan 1 peserta" }));
    expect(await within(dialog).findByText("Salah satu peserta yang dipilih sudah tidak ada. Muat ulang daftar.")).toBeTruthy();
    await waitFor(() => {
      expect(daftar.mock.calls.length).toBeGreaterThan(panggilanAwal);
    });
    expect(screen.queryByRole("heading", { name: "Data tidak ditemukan" })).toBeNull();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Manajemen");
    expect(within(dialog).getByRole("button", { name: "Tambahkan peserta" }).hasAttribute("disabled")).toBe(true);
  });

  test("tambah anggota: semua peserta sudah anggota = keadaan kosong dengan tautan 'Tambah peserta baru'", async () => {
    renderDetail({ pes: { daftar: () => ok(halaman([peserta()])) } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Tambah anggota" }));
    const dialog = screen.getByRole("dialog");
    expect(await within(dialog).findByText("Semua peserta perusahaan sudah ada di grup ini.")).toBeTruthy();
    expect(within(dialog).getByRole("link", { name: "Tambah peserta baru" }).getAttribute("href")).toBe("/peserta/tambah");
    expect(within(dialog).queryByRole("checkbox")).toBeNull();
  });

  test("keluarkan tepat dua anggota menyebut kedua nama; kotak 'pilih semua' setengah terpilih; baris terpilih bertanda", async () => {
    renderDetail();
    await screen.findByRole("table");
    const semuaKotak = screen.getByRole<HTMLInputElement>("checkbox", { name: "Pilih semua anggota di halaman ini" });
    expect(semuaKotak.indeterminate).toBe(false);
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih Budi Santoso" }));
    expect(semuaKotak.indeterminate).toBe(true);
    expect(semuaKotak.checked).toBe(false);
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih Dewi Lestari" }));
    fireEvent.click(screen.getByRole("button", { name: "Keluarkan dari grup" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText(/Budi Santoso dan Dewi Lestari tidak lagi masuk grup ini/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Pilih Hendra Gunawan" }));
    expect(semuaKotak.indeterminate).toBe(false);
    expect(semuaKotak.checked).toBe(true);
    expect(screen.getByRole("checkbox", { name: "Pilih Hendra Gunawan" }).closest("tr")?.hasAttribute("data-terpilih")).toBe(true);
  });

  test("hapus: penghitung 0/500, galat alasan hilang saat mengetik, tombol hapus tetap solid", async () => {
    renderDetail();
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Hapus grup" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("0/500")).toBeTruthy();
    const konfirmasi = within(dialog).getByRole("button", { name: "Hapus grup" });
    expect(konfirmasi.className).toContain("rs-btn--destructive");
    fireEvent.click(konfirmasi);
    expect(within(dialog).getByText(PESAN_ISIAN.alasanWajib)).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText(/Alasan penghapusan/), { target: { value: "Grup digabung" } });
    expect(within(dialog).queryByText(PESAN_ISIAN.alasanWajib)).toBeNull();
    expect(within(dialog).getByText("13/500")).toBeTruthy();
  });

  test("ganti nama: nama dengan penghitung dan placeholder contoh; banner 3129 memakai kalimat layar tetap dengan ikon peringatan", async () => {
    const gantiNama = vi.fn(() => gagal(409, RC.grupSudahDiubah));
    renderDetail({ api: { gantiNama } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Ganti nama" }));
    const dialog = screen.getByRole("dialog", { name: "Ganti nama grup" });
    expect(within(dialog).getByText("9/100")).toBeTruthy();
    expect(within(dialog).getByPlaceholderText("Contoh: Kantor Pusat Jakarta")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan" }));
    const banner = await within(dialog).findByRole("status");
    expect(banner.textContent).toContain("Nama grup berubah sejak Anda membukanya. Muat ulang untuk melihat nama terbaru, lalu ulangi perubahan Anda.");
    // Ikon SVG peringatan, bukan simbol teks "!".
    expect(banner.querySelector("svg")).not.toBeNull();
    expect(banner.textContent).not.toContain("!");
  });
});

describe("DaftarPeserta dengan grup (US-1919, CR-051 P3)", () => {
  const kg = klienGrup({
    daftar: () => ok(halaman([grup(), grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang", member_count: 24 })])),
  });

  test("kolom Grup (dua butir lalu +N), panel Grup, dan saringan; tanpa pelanggaran a11y", async () => {
    const daftar = vi.fn(() =>
      ok(
        halaman([
          peserta({
            groups: [
              { corporate_participant_group_id: GID, name: "Manajemen" },
              { corporate_participant_group_id: GID2, name: "Gudang Cikarang" },
              { corporate_participant_group_id: "3", name: "Shift A" },
            ],
          }),
        ]),
      ),
    );
    const { container } = render(<DaftarPeserta csrfToken="c" klien={klienPeserta({ daftar })} klienGrup={kg} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Peserta perusahaan Anda, urut nama" });
    // Hanya sel Grup desktop yang berlabel daftar; ringkasan ponsel diberi label lewat dt "Grup" (TD-1140).
    const sel = within(tabel).getByRole("list", { name: "Grup peserta" });
    expect(sel.closest("td")?.classList.contains("rs-kol-lebar")).toBe(true);
    expect(ringkasPonsel(within(tabel).getAllByRole("row")[1] ?? tabel)[2]).toBe("Grup=ManajemenGudang Cikarang+1dan 1 grup lain");
    expect(within(sel).getAllByRole("listitem").map((l) => l.textContent)).toEqual(["Manajemen", "Gudang Cikarang", "+1dan 1 grup lain"]);
    await waitFor(() => {
      expect(screen.getByRole("navigation", { name: "Grup" })).toBeTruthy();
    });
    expect(screen.getByRole("link", { name: "Kelola" }).getAttribute("href")).toBe("/peserta/grup");
    expect(screen.getByRole("navigation", { name: "Bagian Peserta" })).toBeTruthy();
    // Tautan impor CSV (CR-051 P5, US-1907) menuju halaman impor.
    expect(screen.getByRole("link", { name: "Impor dari berkas" }).getAttribute("href")).toBe("/peserta/impor");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("saringan lewat dropdown: group_id, lalu 'Tanpa grup' (ungrouped), lalu semua; chip saringan dapat dihapus", async () => {
    const daftar = vi.fn(() => ok(halaman([peserta()])));
    render(<DaftarPeserta csrfToken="c" klien={klienPeserta({ daftar })} klienGrup={kg} />, dalamMain);
    await screen.findByRole("table");
    const pilih = await screen.findByLabelText("Grup:");
    fireEvent.click(pilih);
    expect(within(screen.getByRole("listbox")).getAllByRole("option")).toHaveLength(4);
    fireEvent.click(screen.getByRole("option", { name: "Gudang Cikarang" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith({ grupId: GID2 });
    });
    expect(await screen.findByText("Grup: Gudang Cikarang")).toBeTruthy();
    fireEvent.click(pilih);
    fireEvent.click(screen.getByRole("option", { name: "Tanpa grup" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith({ tanpaGrup: true });
    });
    fireEvent.click(screen.getByRole("button", { name: "Hapus saringan grup" }));
    await waitFor(() => {
      expect(daftar).toHaveBeenLastCalledWith({});
    });
    expect(screen.queryByText(/^Grup: /)).toBeNull();
  });

  test("saringan lewat panel kiri; hasil kosong menampilkan keadaan kosong khusus saringan", async () => {
    const daftar = vi.fn((c: { grupId?: string }) => (c.grupId === undefined ? ok(halaman([peserta()])) : ok(halaman<RingkasanPeserta>([]))));
    render(<DaftarPeserta csrfToken="c" klien={klienPeserta({ daftar })} klienGrup={kg} />, dalamMain);
    await screen.findByRole("table");
    const panel = await screen.findByRole("navigation", { name: "Grup" });
    fireEvent.click(await within(panel).findByRole("button", { name: /Gudang Cikarang/ }));
    expect(await screen.findByRole("heading", { name: "Grup ini belum punya anggota" })).toBeTruthy();
    expect(within(panel).getByRole("button", { name: /Gudang Cikarang/ }).getAttribute("aria-current")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan semua peserta" }));
    expect(await screen.findByRole("table")).toBeTruthy();
  });

  test("daftar grup gagal dimuat: daftar peserta tetap berfungsi", async () => {
    render(
      <DaftarPeserta csrfToken="c" klien={klienPeserta({ daftar: () => ok(halaman([peserta()])) })} klienGrup={klienGrup({ daftar: () => gagal(503, RC.tidakDitemukan) })} />,
      dalamMain,
    );
    expect(await screen.findByRole("table")).toBeTruthy();
    // Gagal dimuat bukan "belum ada grup": panel memberi galat dengan "Coba lagi".
    expect(await screen.findByText("Daftar grup tidak dapat dimuat.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Coba lagi" })).toBeTruthy();
  });
});

describe("PilihGrup", () => {
  const semua = [grup(), grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang", member_count: 24 })];
  const muat = (grupDaftar: readonly Grup[] | null, o: Partial<SemuaGrup> = {}): SemuaGrup => ({
    grup: grupDaftar,
    gagal: null,
    terpotong: false,
    muatUlang: vi.fn(),
    ...o,
  });

  test("pilih, lepas, dan batas 50; jumlah anggota di kanan; kotak centang sama dengan tabel", () => {
    const ubah = vi.fn();
    const { rerender } = render(<PilihGrup semua={muat(semua)} dipilih={[]} ubah={ubah} />);
    const pemicu = screen.getByRole("button", { name: "Pilih grup" });
    expect(pemicu.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(pemicu);
    expect(pemicu.getAttribute("aria-expanded")).toBe("true");
    expect(pemicu.getAttribute("aria-controls")).toBe(screen.getByRole("group", { name: "Pilihan grup" }).id);
    expect(screen.getByText("24 anggota")).toBeTruthy();
    const kotak = screen.getByRole("checkbox", { name: /Manajemen/ });
    expect(kotak.className).toContain("rs-check__input");
    fireEvent.click(kotak);
    expect(ubah).toHaveBeenLastCalledWith([GID]);
    rerender(<PilihGrup semua={muat(semua)} dipilih={[GID]} ubah={ubah} />);
    fireEvent.click(screen.getByRole("button", { name: "Lepas grup Manajemen" }));
    expect(ubah).toHaveBeenLastCalledWith([]);
    const lima0 = Array.from({ length: 50 }, (_, i) => `id-${String(i)}`);
    rerender(<PilihGrup semua={muat(semua)} dipilih={lima0} ubah={ubah} />);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /Gudang Cikarang/ }).disabled).toBe(true);
  });

  test("pencarian menyaring daftar; Escape menutup dan fokus kembali ke pemicu", () => {
    render(<PilihGrup semua={muat(semua)} dipilih={[]} ubah={vi.fn()} />);
    const pemicu = screen.getByRole("button", { name: "Pilih grup" });
    fireEvent.click(pemicu);
    fireEvent.change(screen.getByRole("searchbox", { name: "Cari grup" }), { target: { value: "gudang" } });
    expect(screen.queryByRole("checkbox", { name: /Manajemen/ })).toBeNull();
    expect(screen.getByRole("checkbox", { name: /Gudang Cikarang/ })).toBeTruthy();
    fireEvent.change(screen.getByRole("searchbox", { name: "Cari grup" }), { target: { value: "zzz" } });
    expect(screen.getByText("Tidak ada grup yang cocok.")).toBeTruthy();
    fireEvent.keyDown(screen.getByRole("searchbox", { name: "Cari grup" }), { key: "Escape" });
    expect(screen.queryByRole("group", { name: "Pilihan grup" })).toBeNull();
    expect(document.activeElement).toBe(pemicu);
    expect(pemicu.getAttribute("aria-expanded")).toBe("false");
  });

  test("belum ada grup: tombol nonaktif dengan petunjuk membuat grup", () => {
    render(<PilihGrup semua={muat([])} dipilih={[]} ubah={vi.fn()} />);
    expect(screen.getByRole("button", { name: "Pilih grup" }).hasAttribute("disabled")).toBe(true);
    expect(screen.getByText(/Belum ada grup/)).toBeTruthy();
  });

  test("gagal memuat bukan 'belum ada grup': galat dengan 'Coba lagi'; terpotong 500 diberi catatan", () => {
    const muatUlang = vi.fn();
    const { unmount } = render(<PilihGrup semua={muat(null, { gagal: galatGrup(503, null), muatUlang })} dipilih={[]} ubah={vi.fn()} />);
    expect(screen.getByText("Daftar grup tidak dapat dimuat")).toBeTruthy();
    expect(screen.queryByText(/Belum ada grup/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Coba lagi" }));
    expect(muatUlang).toHaveBeenCalled();
    unmount();
    render(<PilihGrup semua={muat(semua, { terpotong: true })} dipilih={[]} ubah={vi.fn()} />);
    expect(screen.getByText(/Hanya 500 grup pertama yang ditampilkan/)).toBeTruthy();
  });
});

describe("Tambah dan detail peserta dengan grup", () => {
  test("tambah peserta mengirim group_ids dari pemilih grup", async () => {
    const tambah = vi.fn((x: { corporate_participant_id: string; full_name: string }) =>
      ok({ peserta: detailPeserta({ corporate_participant_id: x.corporate_participant_id, full_name: x.full_name }), baru: true }),
    );
    render(
      <TambahPeserta
        csrfToken="c"
        buatId={() => P1}
        klien={klienPeserta({ tambah })}
        klienGrup={klienGrup({ daftar: () => ok(halaman([grup(), grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang" })])) })}
      />,
      dalamMain,
    );
    fireEvent.change(screen.getByLabelText("Nama lengkap"), { target: { value: "Budi Santoso" } });
    fireEvent.change(screen.getByLabelText("Email"), { target: { value: "budi@contoh.co.id" } });
    fireEvent.change(screen.getByLabelText("Tanggal"), { target: { value: "17" } });
    fireEvent.click(screen.getByLabelText("Bulan"));
    fireEvent.click(screen.getByRole("option", { name: "Mei" }));
    fireEvent.change(screen.getByLabelText("Tahun"), { target: { value: "1990" } });
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Pilih grup" }).hasAttribute("disabled")).toBe(false);
    });
    fireEvent.click(screen.getByRole("button", { name: "Pilih grup" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /Gudang Cikarang/ }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    await waitFor(() => {
      expect(tambah).toHaveBeenCalled();
    });
    const kiriman = tambah.mock.calls[0]?.[0] as unknown as { group_ids?: string[] };
    expect(kiriman.group_ids).toEqual([GID2]);
  });

  test("negatif: grup perusahaan lain di group_ids (404) tidak menyimpan peserta dan memberi pesan tentang grup", async () => {
    const tambah = vi.fn(() => gagal(404, RC.tidakDitemukan));
    render(
      <TambahPeserta csrfToken="c" buatId={() => P1} klien={klienPeserta({ tambah })} klienGrup={klienGrup({ daftar: () => ok(halaman([grup()])) })} />,
      dalamMain,
    );
    fireEvent.change(screen.getByLabelText("Nama lengkap"), { target: { value: "Budi Santoso" } });
    fireEvent.change(screen.getByLabelText("Email"), { target: { value: "budi@contoh.co.id" } });
    fireEvent.change(screen.getByLabelText("Tanggal"), { target: { value: "17" } });
    fireEvent.click(screen.getByLabelText("Bulan"));
    fireEvent.click(screen.getByRole("option", { name: "Mei" }));
    fireEvent.change(screen.getByLabelText("Tahun"), { target: { value: "1990" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect(await screen.findByText(/Salah satu grup yang dipilih tidak ditemukan/)).toBeTruthy();
  });

  test("detail peserta menampilkan grup sebagai tautan ke halaman grup", async () => {
    render(
      <DetailPeserta
        csrfToken="c"
        id={P1}
        klien={klienPeserta({ detail: () => ok(detailPeserta({ groups: [{ corporate_participant_group_id: GID, name: "Manajemen" }] })) })}
        klienGrup={klienGrup({})}
      />,
      dalamMain,
    );
    const tautan = await screen.findByRole("link", { name: "Manajemen" });
    expect(tautan.getAttribute("href")).toBe(`/peserta/grup/${GID}`);
  });

  test("ubah peserta: perubahan grup lewat endpoint keanggotaan (tambah dan keluarkan), lalu detail dimuat ulang", async () => {
    const detail = vi
      .fn()
      .mockImplementationOnce(() => ok(detailPeserta({ groups: [{ corporate_participant_group_id: GID, name: "Manajemen" }] })))
      .mockImplementation(() => ok(detailPeserta({ version: 3, groups: [{ corporate_participant_group_id: GID2, name: "Gudang Cikarang" }] })));
    const ubah = vi.fn(() => ok(detailPeserta({ version: 3, groups: [{ corporate_participant_group_id: GID, name: "Manajemen" }] })));
    const tambahAnggota = vi.fn(() => ubahMembers(1, 25));
    const keluarkanAnggota = vi.fn(() => ubahMembers(1, 2));
    render(
      <DetailPeserta
        csrfToken="c"
        id={P1}
        klien={klienPeserta({ detail, ubah })}
        klienGrup={klienGrup({ daftar: () => ok(halaman([grup(), grup({ corporate_participant_group_id: GID2, name: "Gudang Cikarang" })])), tambahAnggota, keluarkanAnggota })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    expect(screen.getByRole("button", { name: "Lepas grup Manajemen" })).toBeTruthy();
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Pilih grup" }).hasAttribute("disabled")).toBe(false);
    });
    fireEvent.click(screen.getByRole("button", { name: "Pilih grup" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /Gudang Cikarang/ }));
    fireEvent.click(screen.getByRole("button", { name: "Lepas grup Manajemen" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    await waitFor(() => {
      expect(tambahAnggota).toHaveBeenCalledWith(GID2, [P1]);
    });
    expect(keluarkanAnggota).toHaveBeenCalledWith(GID, [P1]);
    expect(await screen.findByText("Perubahan data peserta disimpan.")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Gudang Cikarang" })).toBeTruthy();
  });
});
