import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import type React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  PESAN_SUDAH_DIUBAH,
  galatPeserta,
  type DetailPeserta as Detail,
  type GagalPeserta,
  type HalamanApi,
  type KlienPeserta,
  type RingkasanPeserta,
} from "../../lib/peserta/klien.ts";
import { PESAN_ISIAN } from "../../lib/peserta/model.ts";
import { JejakHalaman, PenyediaJejak } from "../JejakHalaman.tsx";
import { DaftarPeserta } from "./DaftarPeserta.tsx";
import { DetailPeserta } from "./DetailPeserta.tsx";
import { TambahPeserta } from "./TambahPeserta.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/peserta/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b" }));

// Pemuatan grup diuji di grup.test.tsx; di sini daftar grup dianggap kosong supaya tes peserta tidak bergantung pada jaringan.
vi.mock("./useSemuaGrup.ts", () => ({
  GRUP_TAMPIL_MAKS: 500,
  useSemuaGrup: () => ({ grup: [], gagal: null, terpotong: false, muatUlang: () => undefined }),
}));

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

/** Teks sel tanpa ringkasan ponsel (KEPUTUSAN-2220: CSS menampilkan sel lebar ATAU ringkasan, tidak keduanya). */
const teksLebar = (el: Element): string => {
  const salin = el.cloneNode(true) as Element;
  for (const r of salin.querySelectorAll(".rs-ringkas-ponsel")) r.remove();
  return salin.textContent;
};
/** Pasangan label=isi ringkasan ponsel di satu baris (TD-1140). */
const ringkasPonsel = (baris: Element): string[] =>
  [...baris.querySelectorAll(".rs-ringkas-ponsel > div")].map((d) => `${d.querySelector("dt")?.textContent ?? ""}=${d.querySelector("dd")?.textContent ?? ""}`);

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_BARU = "0193a1b2-c3d4-7e5f-8a6b-000000000001";

const ringkasan = (o: Partial<RingkasanPeserta> = {}): RingkasanPeserta => ({
  corporate_participant_id: ID,
  full_name: "Budi Santoso",
  email_masked: "b***@contoh.co.id",
  phone_masked: "****7788",
  employee_number: "KRY-001",
  groups: [],
  ...o,
});

const detail = (o: Partial<Detail> = {}): Detail => ({
  corporate_participant_id: ID,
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

const halaman = (items: readonly RingkasanPeserta[], nextCursor: string | null = null): HalamanApi<RingkasanPeserta> => ({
  items,
  hasMore: nextCursor !== null,
  nextCursor,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
/** Galat seperti dari klien sungguhan (`galatPeserta`), dengan `errors[]` per isian bila ada. */
const gagal = (status: number, kode: string, isian: Record<string, string> = {}): Promise<GagalPeserta> =>
  Promise.resolve(
    galatPeserta(
      status,
      amplopGalat(
        kode,
        Object.entries(isian).map(([field, message]) => ({ field, code: "x", message })),
      ),
    ),
  );
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienPeserta>): KlienPeserta => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
  tambah: tidakDipakai,
  ubah: tidakDipakai,
  hapus: tidakDipakai,
  ...o,
});

const isi = (label: string | RegExp, nilai: string) => {
  fireEvent.change(screen.getByLabelText(label), { target: { value: nilai } });
};

const NAMA_BULAN_UJI = ["Januari", "Februari", "Maret", "April", "Mei", "Juni", "Juli", "Agustus", "September", "Oktober", "November", "Desember"];

/** Pilih bulan lewat combobox bergaya (buka tombol, klik opsi). */
const pilihBulan = (bulan: string) => {
  fireEvent.click(screen.getByLabelText("Bulan"));
  fireEvent.click(screen.getByRole("option", { name: NAMA_BULAN_UJI[Number(bulan) - 1] ?? "" }));
};

/** Isi kelompok tanggal lahir: tanggal, bulan (nilai 1-12), tahun (KEPUTUSAN-1487). */
const isiTanggal = (hari: string, bulan: string, tahun: string) => {
  isi("Tanggal", hari);
  pilihBulan(bulan);
  isi("Tahun", tahun);
};

/** Nilai terpilih combobox bulan = nilai input tersembunyi `birth_month` (kosong bila belum dipilih). */
const nilaiBulan = () => document.querySelector<HTMLInputElement>('input[name="birth_month"]')?.value ?? "";

const bagianTanggal = () => [
  screen.getByLabelText<HTMLInputElement>("Tanggal"),
  screen.getByLabelText("Bulan"),
  screen.getByLabelText<HTMLInputElement>("Tahun"),
];

describe("DaftarPeserta (US-1918 AC1-AC2)", () => {
  test("tabel: nama + nomor induk, kontak tersamar dari server, baris dapat diklik ke detail; satu h1; tanpa pelanggaran a11y", async () => {
    const { container } = render(
      <DaftarPeserta
        csrfToken="c"
        klien={klien({
          daftar: () =>
            ok(
              halaman([
                ringkasan(),
                ringkasan({ corporate_participant_id: "b", full_name: "Dewi Lestari", email_masked: null, employee_number: null, phone_masked: "****2051" }),
              ]),
            ),
        })}
      />,
      dalamMain,
    );
    const tabel = await screen.findByRole("table", { name: "Peserta perusahaan Anda, urut nama" });
    expect(within(tabel).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Nama", "Email", "Nomor HP", "Grup", "Buka detail"]);
    const baris = within(tabel).getAllByRole("row").slice(1);
    expect(baris.map((b) => within(b).getAllByRole("cell").map(teksLebar))).toEqual([
      ["Budi SantosoNo. induk KRY-001", "b***@contoh.co.id", "•••• 7788", "—Tidak ada grup", ""],
      // Baris kedua selalu ada supaya tinggi baris rata.
      ["Dewi LestariNo. induk —Tidak ada", "—Tidak ada", "•••• 2051", "—Tidak ada grup", ""],
    ]);
    for (const b of baris) expect(b.className).toContain("rs-dt__baris-klik");
    // Ponsel (TD-1140): Email, Nomor HP, dan Grup disembunyikan (rs-kol-lebar), tampil berlabel di bawah nama.
    expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
    expect(within(tabel).getAllByRole("columnheader").filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Nama", "Buka detail"]);
    expect(baris.map(ringkasPonsel)).toEqual([
      ["Email=b***@contoh.co.id", "Nomor HP=•••• 7788", "Grup=—Tidak ada grup"],
      ["Email=—Tidak ada", "Nomor HP=•••• 2051", "Grup=—Tidak ada grup"],
    ]);
    const tautan = within(tabel).getByRole("link", { name: "Budi Santoso" });
    expect(tautan.getAttribute("href")).toBe(`/peserta/${ID}`);
    expect(tautan.hasAttribute("data-row-link")).toBe(true);
    expect(screen.getAllByRole("heading", { level: 1 }).map((h) => h.textContent)).toEqual(["Peserta"]);
    expect(screen.getByRole("link", { name: "Tambah peserta" }).getAttribute("href")).toBe("/peserta/tambah");
    // Impor CSV (CR-051 P5, US-1907): tautan di kepala halaman.
    expect(screen.getByRole("link", { name: "Impor dari berkas" }).getAttribute("href")).toBe("/peserta/impor");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("kosong: 'Belum ada peserta' dengan tombol 'Tambah peserta' (AC1)", async () => {
    const { container } = render(<DaftarPeserta csrfToken="c" klien={klien({ daftar: () => ok(halaman([])) })} />, dalamMain);
    const kosong = await screen.findByRole("region", { name: "Belum ada peserta" });
    expect(within(kosong).getByRole("link", { name: "Tambah peserta" }).getAttribute("href")).toBe("/peserta/tambah");
    expect(within(kosong).getByRole("link", { name: "Impor dari berkas CSV" }).getAttribute("href")).toBe("/peserta/impor");
    expect(screen.queryByRole("table")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("cari: teks dikirim sebagai q (dipangkas); tanpa hasil = 'Tidak ada peserta yang cocok'; 'Hapus pencarian' kembali ke semua", async () => {
    const daftar = vi.fn((c?: { q?: string }) => (c?.q === undefined ? ok(halaman([ringkasan()])) : ok(halaman([]))));
    render(<DaftarPeserta csrfToken="c" jedaCari={0} klien={klien({ daftar })} />, dalamMain);
    await screen.findByRole("table");
    const kotak = screen.getByRole("searchbox", { name: "Cari peserta" });
    expect(kotak.getAttribute("maxlength")).toBe("100");
    fireEvent.change(kotak, { target: { value: "  zzz " } });
    expect(await screen.findByRole("heading", { level: 2, name: "Tidak ada peserta yang cocok" })).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith({ q: "zzz" });
    fireEvent.click(screen.getByRole("button", { name: "Hapus pencarian" }));
    expect(await screen.findByRole("table", { name: "Peserta perusahaan Anda, urut nama" })).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith({});
    expect((kotak as HTMLInputElement).value).toBe("");
  });

  test("cari: Enter mengirim seketika; jawaban lama yang tiba belakangan tidak menimpa hasil terbaru", async () => {
    let lepasLama: ((v: { ok: true; data: HalamanApi<RingkasanPeserta> }) => void) | undefined;
    const daftar = vi.fn((c?: { q?: string }) => {
      if (c?.q === "budi") return new Promise<{ ok: true; data: HalamanApi<RingkasanPeserta> }>((r) => (lepasLama = r));
      if (c?.q === "dewi") return ok(halaman([ringkasan({ corporate_participant_id: "d", full_name: "Dewi Lestari" })]));
      return ok(halaman([ringkasan()]));
    });
    render(<DaftarPeserta csrfToken="c" jedaCari={60_000} klien={klien({ daftar })} />, dalamMain);
    await screen.findByRole("table");
    const kotak = screen.getByRole("searchbox", { name: "Cari peserta" });
    fireEvent.change(kotak, { target: { value: "budi" } });
    fireEvent.submit(screen.getByRole("search", { name: "Cari peserta" }));
    fireEvent.change(kotak, { target: { value: "dewi" } });
    fireEvent.submit(screen.getByRole("search", { name: "Cari peserta" }));
    expect(await screen.findByRole("link", { name: "Dewi Lestari" })).toBeTruthy();
    await act(async () => {
      lepasLama?.({ ok: true, data: halaman([ringkasan({ full_name: "Budi Lama" })]) });
      await Promise.resolve();
    });
    expect(screen.queryByText("Budi Lama")).toBeNull();
    expect(screen.getByRole("link", { name: "Dewi Lestari" })).toBeTruthy();
  });

  test("halaman berikutnya dengan cursor dan pencarian yang sama; tombol hilang saat habis", async () => {
    const daftar = vi.fn((c?: { q?: string; cursor?: string }) =>
      c?.cursor === undefined
        ? ok(halaman([ringkasan()], "k2"))
        : ok(halaman([ringkasan({ corporate_participant_id: "e", full_name: "Eko Prasetyo" })])),
    );
    render(<DaftarPeserta csrfToken="c" klien={klien({ daftar })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("Eko Prasetyo")).toBeTruthy();
    expect(screen.getByText("Budi Santoso")).toBeTruthy();
    expect(daftar).toHaveBeenLastCalledWith({ cursor: "k2" });
    expect(screen.queryByRole("button", { name: "Muat lebih banyak" })).toBeNull();
  });

  test("pemberitahuan sesudah hapus (?dihapus=1) menyebut pesanan terkonfirmasi tidak berubah", async () => {
    render(<DaftarPeserta csrfToken="c" dihapus klien={klien({ daftar: () => ok(halaman([])) })} />, dalamMain);
    await screen.findByRole("region", { name: "Belum ada peserta" });
    const pesan = screen.getByText("Peserta dihapus").closest("[role=status]");
    expect(pesan?.textContent).toContain("Pesanan yang sudah dikonfirmasi tidak berubah.");
  });

  test("negatif: 403 perusahaan belum Aktif = layar akses tanpa tabel (AC12); 401 = alih ke masuk; 503 = pesan", async () => {
    const satu = render(<DaftarPeserta csrfToken="c" klien={klien({ daftar: () => gagal(403, RC.tidakDiizinkan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    satu.unmount();
    const arahkan = vi.fn();
    const dua = render(<DaftarPeserta csrfToken="c" arahkan={arahkan} klien={klien({ daftar: () => gagal(401, RC.belumLogin) })} />, dalamMain);
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/auth/login");
    });
    dua.unmount();
    render(<DaftarPeserta csrfToken="c" klien={klien({ daftar: () => gagal(503, "9999") })} />, dalamMain);
    expect((await screen.findByRole("alert")).textContent).toContain("Daftar peserta tidak dapat dimuat");
  });
});

describe("TambahPeserta (US-1918 AC3-AC6, AC13)", () => {
  test("negatif: tombol simpan tidak pernah nonaktif; isian kosong = galat per isian, fokus ke isian pertama, tanpa permintaan", async () => {
    const tambah = vi.fn();
    const { container } = render(<TambahPeserta csrfToken="c" buatId={() => ID_BARU} klien={klien({ tambah })} />, dalamMain);
    const simpan = screen.getByRole("button", { name: "Simpan peserta" });
    expect(simpan.hasAttribute("disabled")).toBe(false);
    fireEvent.click(simpan);
    await waitFor(() => {
      expect(document.activeElement).toBe(screen.getByLabelText("Nama lengkap"));
    });
    expect(screen.getByLabelText("Nama lengkap").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByText(PESAN_ISIAN.namaWajib)).toBeTruthy();
    // Galat kontak tampil sekali, menggantikan hint email, dan menandai email serta nomor HP.
    expect(screen.getAllByText(PESAN_ISIAN.kontakWajib)).toHaveLength(1);
    expect(screen.queryByText("Isi email, nomor HP, atau keduanya.")).toBeNull();
    for (const label of ["Email", "Nomor HP"]) {
      const el = screen.getByLabelText(label);
      expect(el.getAttribute("aria-invalid"), label).toBe("true");
      const ids = (el.getAttribute("aria-describedby") ?? "").split(" ");
      expect(ids.map((id) => document.getElementById(id)?.textContent ?? "").join("|"), label).toContain(PESAN_ISIAN.kontakWajib);
    }
    // Tanggal lahir: satu pesan untuk kelompok, ketiga bagian ditandai.
    expect(screen.getAllByText(PESAN_ISIAN.tanggalLahirWajib)).toHaveLength(1);
    for (const el of bagianTanggal()) expect(el.getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByRole("group", { name: "Tanggal lahir" })).toBeTruthy();
    expect(tambah).not.toHaveBeenCalled();
    expect(simpan.hasAttribute("disabled")).toBe(false);
    // NIK tidak tersedia sampai PT-66 (AC6).
    expect(screen.queryByLabelText(/NIK/)).toBeNull();
    expect(screen.getAllByRole("heading", { level: 1 }).map((h) => h.textContent)).toEqual(["Tambah peserta"]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("berhasil: UUIDv7 formulir terkirim, isian dipangkas; formulir dikosongkan dengan ID baru dan pemberitahuan menaut detail", async () => {
    const ids = [ID_BARU, "0193a1b2-c3d4-7e5f-8a6b-000000000002"];
    let i = 0;
    const tambah = vi.fn((x: { corporate_participant_id: string; full_name: string }) =>
      ok({ peserta: detail({ corporate_participant_id: x.corporate_participant_id, full_name: x.full_name }), baru: true }),
    );
    render(<TambahPeserta csrfToken="c" buatId={() => ids[i++] ?? "habis"} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", " Budi Santoso ");
    isi("Email", "budi.santoso@contoh.co.id");
    isiTanggal("17", "5", "1990");
    isi("Nomor induk karyawan (opsional)", "KRY-001");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    const pesan = await screen.findByRole("status");
    expect(pesan.textContent).toContain("Budi Santoso sudah masuk daftar peserta.");
    expect(within(pesan).getByRole("link", { name: "Lihat data Budi Santoso" }).getAttribute("href")).toBe(`/peserta/${ID_BARU}`);
    expect(tambah).toHaveBeenCalledWith({
      corporate_participant_id: ID_BARU,
      full_name: "Budi Santoso",
      email: "budi.santoso@contoh.co.id",
      phone: null,
      birth_date: "1990-05-17",
      employee_number: "KRY-001",
    });
    expect(screen.getByLabelText<HTMLInputElement>("Nama lengkap").value).toBe("");
    expect(bagianTanggal().map((el) => (el.tagName === "BUTTON" ? nilaiBulan() : (el as HTMLInputElement).value))).toEqual(["", "", ""]);
    await waitFor(() => {
      expect(pesan.parentElement?.contains(document.activeElement)).toBe(true);
    });
    // Peserta berikutnya memakai ID baru.
    isi("Nama lengkap", "Dewi Lestari");
    isi("Nomor HP", "081300002051");
    isiTanggal("2", "1", "1992");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    await waitFor(() => {
      expect(tambah).toHaveBeenCalledTimes(2);
    });
    expect(tambah.mock.calls[1]?.[0].corporate_participant_id).toBe("0193a1b2-c3d4-7e5f-8a6b-000000000002");
  });

  test("negatif ganda (3126): galat di isian email dan nomor induk; isian lain tetap; tanpa data peserta lain (AC5)", async () => {
    const tambah = vi.fn(() =>
      gagal(409, RC.pesertaDuplikat, {
        email: "Email sudah dipakai peserta lain di perusahaan Anda",
        employee_number: "Nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda",
      }),
    );
    render(<TambahPeserta csrfToken="c" buatId={() => ID_BARU} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Email", "budi.santoso@contoh.co.id");
    isiTanggal("17", "5", "1990");
    isi("Nomor induk karyawan (opsional)", "KRY-001");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Peserta belum disimpan");
    const email = screen.getByLabelText("Email");
    expect(email.getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByText("Email sudah dipakai peserta lain di perusahaan Anda")).toBeTruthy();
    expect(screen.getByLabelText("Nomor induk karyawan (opsional)").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByLabelText("Nama lengkap").getAttribute("aria-invalid")).toBeNull();
    expect(screen.getByLabelText<HTMLInputElement>("Nama lengkap").value).toBe("Budi Santoso");
    expect((email as HTMLInputElement).value).toBe("budi.santoso@contoh.co.id");
    await waitFor(() => {
      expect(document.activeElement).toBe(email);
    });
  });

  test("negatif validasi server (1001, server tetap penentu): `contact` menandai email dan nomor HP, tanggal lahir di kelompoknya", async () => {
    const tambah = vi.fn(() =>
      gagal(422, RC.dataTidakValid, {
        contact: "Isi email atau nomor HP",
        birth_date: "Tanggal lahir tidak boleh lebih dari 120 tahun lalu",
      }),
    );
    render(<TambahPeserta csrfToken="c" buatId={() => ID_BARU} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Email", "budi@contoh.co.id");
    isiTanggal("17", "5", "1990");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect(await screen.findByText("Tanggal lahir tidak boleh lebih dari 120 tahun lalu")).toBeTruthy();
    expect(screen.getAllByText("Isi email atau nomor HP")).toHaveLength(1);
    expect(screen.getByLabelText("Email").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByLabelText("Nomor HP").getAttribute("aria-invalid")).toBe("true");
    for (const el of bagianTanggal()) expect(el.getAttribute("aria-invalid")).toBe("true");
  });

  test("negatif tanggal lahir di layar: 31 April dan masa depan ditolak tanpa permintaan; fokus ke bagian tanggal", async () => {
    const tambah = vi.fn();
    render(<TambahPeserta csrfToken="c" buatId={() => ID_BARU} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Email", "budi@contoh.co.id");
    isiTanggal("31", "4", "1990");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect(await screen.findByText(PESAN_ISIAN.tanggalLahirTidakSah)).toBeTruthy();
    await waitFor(() => {
      expect(document.activeElement).toBe(screen.getByLabelText("Tanggal"));
    });
    isiTanggal("1", "1", String(new Date().getFullYear() + 2));
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect(await screen.findByText(PESAN_ISIAN.tanggalLahirMasaDepan)).toBeTruthy();
    expect(screen.getByLabelText("Email").getAttribute("aria-invalid")).toBeNull();
    expect(tambah).not.toHaveBeenCalled();
  });

  test("negatif jaringan (503): ID formulir tetap untuk kiriman ulang dan isian tidak hilang", async () => {
    const buatId = vi.fn(() => ID_BARU);
    const tambah = vi.fn(() => gagal(503, "9999"));
    render(<TambahPeserta csrfToken="c" buatId={buatId} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Nomor HP", "081300002051");
    isiTanggal("17", "5", "1990");
    const simpan = screen.getByRole("button", { name: "Simpan peserta" });
    fireEvent.click(simpan);
    expect((await screen.findByRole("alert")).textContent).toContain("Layanan sedang tidak tersedia");
    fireEvent.click(simpan);
    await waitFor(() => {
      expect(tambah).toHaveBeenCalledTimes(2);
    });
    const dipakai = tambah.mock.calls.map((c) => (c as unknown as [{ corporate_participant_id: string }])[0].corporate_participant_id);
    expect(dipakai).toEqual([ID_BARU, ID_BARU]);
    expect(buatId).toHaveBeenCalledTimes(1);
    expect(screen.getByLabelText<HTMLInputElement>("Nama lengkap").value).toBe("Budi Santoso");
    expect(bagianTanggal().map((el) => (el.tagName === "BUTTON" ? nilaiBulan() : (el as HTMLInputElement).value))).toEqual(["17", "5", "1990"]);
  });

  test("idempotensi (AC13): kiriman ulang setelah jaringan putus memakai ID yang sama; 3006 mengganti ID", async () => {
    const ids = ["0193a1b2-c3d4-7e5f-8a6b-00000000000a", "0193a1b2-c3d4-7e5f-8a6b-00000000000b"];
    let i = 0;
    const jawaban = [gagal(503, "9999"), gagal(409, RC.kunciIdempotensiDipakai)];
    const tambah = vi.fn(() => jawaban.shift() ?? ok({ peserta: detail(), baru: false }));
    render(<TambahPeserta csrfToken="c" buatId={() => ids[i++] ?? "habis"} klien={klien({ tambah })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Email", "budi@contoh.co.id");
    isiTanggal("17", "5", "1990");
    const simpan = screen.getByRole("button", { name: "Simpan peserta" });
    fireEvent.click(simpan);
    expect((await screen.findByRole("alert")).textContent).toContain("Layanan sedang tidak tersedia");
    fireEvent.click(simpan);
    expect((await screen.findByRole("alert")).textContent).toContain("Periksa daftar peserta sebelum menambah lagi.");
    fireEvent.click(simpan);
    await screen.findByRole("status");
    const dipakai = tambah.mock.calls.map((c) => (c as unknown as [{ corporate_participant_id: string }])[0].corporate_participant_id);
    expect(dipakai).toEqual([ids[0], ids[0], ids[1]]);
  });

  test("negatif: 403 saat simpan = layar akses (perusahaan tidak lagi Aktif)", async () => {
    render(<TambahPeserta csrfToken="c" buatId={() => ID_BARU} klien={klien({ tambah: () => gagal(403, RC.tidakDiizinkan) })} />, dalamMain);
    isi("Nama lengkap", "Budi Santoso");
    isi("Email", "budi@contoh.co.id");
    isiTanggal("17", "5", "1990");
    fireEvent.click(screen.getByRole("button", { name: "Simpan peserta" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeTruthy();
  });
});

describe("DetailPeserta (US-1918 AC7-AC11)", () => {
  test("detail: data lengkap, tanpa data akun pasien; satu h1; tanpa pelanggaran a11y", async () => {
    const { container } = render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ employee_number: null })) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Budi Santoso" })).toBeTruthy();
    const teks = (dt: string) => screen.getByText(dt, { selector: "dt" }).nextElementSibling?.textContent;
    expect(teks("Email")).toBe("budi.santoso@contoh.co.id");
    expect(teks("Nomor HP")).toBe("+62 812-3456-7788");
    expect(teks("Tanggal lahir")).toBe("17 Mei 1990");
    expect(teks("Nomor induk karyawan")).toBe("Tidak diisi");
    expect(document.body.textContent).not.toMatch(/NIK|hasil pemeriksaan:/);
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("ubah: formulir berisi data tersimpan; simpan mengirim version; berhasil = data baru dan pemberitahuan", async () => {
    const ubah = vi.fn((_id: string, x: { full_name: string }) => ok(detail({ full_name: x.full_name, version: 3 })));
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), ubah })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    const nama = screen.getByLabelText<HTMLInputElement>("Nama lengkap");
    expect(nama.value).toBe("Budi Santoso");
    await waitFor(() => {
      expect(document.activeElement).toBe(nama);
    });
    expect(bagianTanggal().map((el) => (el.tagName === "BUTTON" ? nilaiBulan() : (el as HTMLInputElement).value))).toEqual(["17", "5", "1990"]);
    expect(screen.getByLabelText("Bulan").textContent).toBe("Mei");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Ubah data Budi Santoso");
    fireEvent.change(nama, { target: { value: "Budi Santoso Wijaya" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Budi Santoso Wijaya" })).toBeTruthy();
    expect(screen.getByRole("status").textContent).toContain("Perubahan data peserta disimpan.");
    expect(ubah).toHaveBeenCalledWith(ID, {
      version: 2,
      full_name: "Budi Santoso Wijaya",
      email: "budi.santoso@contoh.co.id",
      phone: "+6281234567788",
      birth_date: "1990-05-17",
      employee_number: "KRY-001",
    });
  });

  test("negatif konflik versi (3127, AC9): pesan 'diubah HR lain' + 'Muat ulang data' memuat data terbaru dan keluar dari mode ubah", async () => {
    const versi = [detail(), detail({ full_name: "Budi S. (diubah HR lain)", version: 3 })];
    const muat = vi.fn(() => ok(versi.shift() ?? detail()));
    const ubah = vi.fn(() => gagal(409, RC.pesertaSudahDiubah));
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: muat, ubah })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    isi("Nomor HP", "081300001111");
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    const peringatan = await screen.findByRole("alert");
    expect(peringatan.textContent).toContain("Data sudah diubah HR lain");
    expect(peringatan.textContent).toContain(PESAN_SUDAH_DIUBAH);
    // Isian HR tidak hilang sampai ia memilih memuat ulang.
    expect(screen.getByLabelText<HTMLInputElement>("Nomor HP").value).toBe("081300001111");
    fireEvent.click(within(peringatan).getByRole("button", { name: "Muat ulang data" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Budi S. (diubah HR lain)" })).toBeTruthy();
    expect(screen.queryByLabelText("Nomor HP")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("Data terbaru sudah dimuat.");
    expect(muat).toHaveBeenCalledTimes(2);
  });

  test("negatif ganda saat ubah (3126): galat di isian nomor HP; isian lain tetap", async () => {
    const ubah = vi.fn(() => gagal(409, RC.pesertaDuplikat, { phone: "Nomor HP sudah dipakai peserta lain di perusahaan Anda" }));
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), ubah })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    isi("Nomor HP", "081300002051");
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText("Nomor HP sudah dipakai peserta lain di perusahaan Anda")).toBeTruthy();
    expect(screen.getByLabelText("Nomor HP").getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByLabelText<HTMLInputElement>("Email").value).toBe("budi.santoso@contoh.co.id");
    expect(screen.queryByRole("button", { name: "Muat ulang data" })).toBeNull();
  });

  test("ubah lalu Batal: kembali ke tampilan data tanpa permintaan", async () => {
    const ubah = vi.fn();
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), ubah })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    isi("Nama lengkap", "");
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByText(PESAN_ISIAN.namaWajib)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(screen.getByRole("heading", { level: 2, name: "Data peserta" })).toBeTruthy();
    expect(ubah).not.toHaveBeenCalled();
  });

  test("hapus (AC10): alertdialog, fokus ke alasan; alasan kosong ditolak di layar; alasan sah dipangkas lalu ke daftar", async () => {
    const hapus = vi.fn(() => ok({ corporate_participant_id: ID, deleted_at: "2026-12-07T05:00:00Z" }));
    const arahkan = vi.fn();
    const { container } = render(
      <DetailPeserta csrfToken="c" id={ID} arahkan={arahkan} klien={klien({ detail: () => ok(detail()), hapus })} />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Hapus peserta" }));
    const dialog = screen.getByRole("alertdialog", { name: "Hapus Budi Santoso?" });
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(dialog.textContent).toContain("Pesanan yang sudah dikonfirmasi tidak berubah.");
    const alasan = within(dialog).getByLabelText("Alasan penghapusan");
    await waitFor(() => {
      expect(document.activeElement).toBe(alasan);
    });
    expect(await pelanggaranA11y(container)).toEqual([]);
    const tombol = within(dialog).getByRole("button", { name: "Hapus peserta" });
    fireEvent.click(tombol);
    expect(within(dialog).getByText(PESAN_ISIAN.alasanWajib)).toBeTruthy();
    expect(alasan.getAttribute("aria-invalid")).toBe("true");
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(alasan, { target: { value: "a".repeat(501) } });
    fireEvent.click(tombol);
    expect(within(dialog).getByText(PESAN_ISIAN.alasanPanjang)).toBeTruthy();
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(alasan, { target: { value: "  Karyawan sudah tidak bekerja di perusahaan " } });
    fireEvent.click(tombol);
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/peserta?dihapus=1");
    });
    expect(hapus).toHaveBeenCalledWith(ID, "Karyawan sudah tidak bekerja di perusahaan");
  });

  test("hapus (AC10): dialog menyebut jumlah pesanan aktif yang memuat peserta dan bahwa pesanan itu tidak berubah; nol = tanpa angka", async () => {
    const { unmount } = render(
      <DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ active_order_count: 3 })) })} />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Hapus peserta" }));
    let dialog = screen.getByRole("alertdialog", { name: "Hapus Budi Santoso?" });
    expect(dialog.textContent).toContain("Peserta ini ada di 3 pesanan aktif.");
    expect(dialog.textContent).toContain("Pesanan itu tidak berubah");
    expect(dialog.textContent).not.toContain("menunggu snapshot");
    unmount();
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail({ active_order_count: 0 })) })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Hapus peserta" }));
    dialog = screen.getByRole("alertdialog", { name: "Hapus Budi Santoso?" });
    expect(dialog.textContent).toContain("Tidak ada pesanan aktif yang memuat peserta ini.");
    expect(dialog.textContent).not.toMatch(/ada di \d+ pesanan aktif/);
  });

  test("hapus: Escape menutup tanpa permintaan dan fokus kembali ke tombol pemicu; 404 = 'Data tidak ditemukan'", async () => {
    const hapus = vi.fn(() => gagal(404, RC.tidakDitemukan));
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), hapus })} />, dalamMain);
    const pemicu = await screen.findByRole("button", { name: "Hapus peserta" });
    pemicu.focus();
    fireEvent.click(pemicu);
    fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => { expect(document.activeElement).toBe(pemicu); });
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.click(pemicu);
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan penghapusan"), { target: { value: "Data ganda" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus peserta" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(screen.queryByText("Budi Santoso")).toBeNull();
  });

  test("negatif 404 di tengah jalan: peserta dihapus HR lain saat diubah atau dimuat ulang = 'Data tidak ditemukan'", async () => {
    const satu = render(
      <DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()), ubah: () => gagal(404, RC.tidakDitemukan) })} />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByLabelText("Nama lengkap")).toBeNull();
    satu.unmount();
    const jawaban = [ok(detail()), gagal(404, RC.tidakDitemukan)];
    render(
      <DetailPeserta
        csrfToken="c"
        id={ID}
        klien={klien({ detail: () => jawaban.shift() ?? gagal(404, RC.tidakDitemukan), ubah: () => gagal(409, RC.pesertaSudahDiubah) })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Ubah data" }));
    fireEvent.click(screen.getByRole("button", { name: "Simpan perubahan" }));
    fireEvent.click(within(await screen.findByRole("alert")).getByRole("button", { name: "Muat ulang data" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByText("Budi Santoso")).toBeNull();
  });

  test("jejak halaman (KEPUTUSAN-1510): 'Peserta › nama', mode ubah 'Peserta › nama › Ubah data'; nama keluar dari mode ubah", async () => {
    render(
      <PenyediaJejak>
        <header>
          <JejakHalaman />
        </header>
        <main>
          <DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail()) })} />
        </main>
      </PenyediaJejak>,
    );
    const jejak = () => screen.getByRole("navigation", { name: "Lokasi halaman" });
    await waitFor(() => {
      expect(within(jejak()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Peserta", "Budi Santoso"]);
    });
    expect(within(jejak()).getByText("Budi Santoso").getAttribute("aria-current")).toBe("page");
    fireEvent.click(screen.getByRole("button", { name: "Ubah data" }));
    await waitFor(() => {
      expect(within(jejak()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Peserta", "Budi Santoso", "Ubah data"]);
    });
    const keNama = within(jejak()).getByRole("link", { name: "Budi Santoso" });
    expect(keNama.getAttribute("href")).toBe(`/peserta/${ID}`);
    fireEvent.click(keNama);
    expect(await screen.findByRole("heading", { level: 2, name: "Data peserta" })).toBeTruthy();
    expect(screen.queryByLabelText("Nama lengkap")).toBeNull();
    await waitFor(() => {
      expect(within(jejak()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Peserta", "Budi Santoso"]);
    });
  });

  test("negatif isolasi (AC11): 404 = 'Data tidak ditemukan' tanpa data; 403 = layar akses (AC12)", async () => {
    const satu = render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => gagal(404, RC.tidakDitemukan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Ubah data" })).toBeNull();
    expect(screen.getByRole("link", { name: "Kembali ke daftar peserta" }).getAttribute("href")).toBe("/peserta");
    satu.unmount();
    render(<DetailPeserta csrfToken="c" id={ID} klien={klien({ detail: () => gagal(403, RC.tidakDiizinkan) })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeTruthy();
  });
});
