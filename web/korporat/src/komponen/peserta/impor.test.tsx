import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import type React from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { Grup, HalamanApi, KlienGrup } from "../../lib/grup/klien.ts";
import { buatKlienImpor, galatImpor, type KlienImpor, type PratinjauImpor } from "../../lib/impor/klien.ts";
import { JENIS_XLSX, TEMPLAT_CSV, periksaBerkas, teksBeda, teksGalatBaris, unduhTemplat } from "../../lib/impor/model.ts";
import { ImporPeserta } from "./ImporPeserta.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

const GID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const PID = "0193a1b2-c3d4-7e5f-8a6b-000000000001";
const ID1 = "0193a1b2-c3d4-7e5f-8a6b-0000000000a1";
const ID2 = "0193a1b2-c3d4-7e5f-8a6b-0000000000a2";
const VERSI = "a".repeat(64);
const VERSI2 = "b".repeat(64);

const grup = (o: Partial<Grup> = {}): Grup => ({
  corporate_participant_group_id: GID,
  name: "Divisi Gudang",
  member_count: 3,
  version: 1,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T04:00:00Z",
  ...o,
});
const halaman = <T,>(items: readonly T[]): HalamanApi<T> => ({ items, hasMore: false, nextCursor: null });
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klienGrup = (items: readonly Grup[] = [grup()]): KlienGrup => ({
  daftar: () => ok(halaman(items)),
  detail: tidakDipakai,
  buat: tidakDipakai,
  gantiNama: tidakDipakai,
  hapus: tidakDipakai,
  anggota: tidakDipakai,
  tambahAnggota: tidakDipakai,
  keluarkanAnggota: tidakDipakai,
});

const pratinjau = (o: Partial<PratinjauImpor> = {}): PratinjauImpor => ({
  preview_version: VERSI,
  participant_group_id: null,
  counts: { row_count: 4, new_count: 1, matched_count: 1, added_to_group_count: 0, invalid_count: 1, duplicate_count: 1 },
  discarded_columns: [6, 7],
  nik_column_discarded: true,
  rows: [
    {
      row_number: 2,
      status: "new",
      full_name: "Budi Santoso",
      email_masked: "b***@contoh.co.id",
      phone_masked: "****7788",
      employee_number: "KRY-002",
      corporate_participant_id: null,
      already_in_group: null,
      differing_fields: [],
      issues: [],
    },
    {
      row_number: 3,
      status: "matched",
      full_name: "Ani L.",
      email_masked: "a***@contoh.co.id",
      phone_masked: null,
      employee_number: null,
      corporate_participant_id: PID,
      already_in_group: false,
      differing_fields: ["full_name"],
      issues: [],
    },
    {
      row_number: 4,
      status: "invalid",
      full_name: null,
      email_masked: null,
      phone_masked: null,
      employee_number: null,
      corporate_participant_id: null,
      already_in_group: null,
      differing_fields: [],
      issues: [{ field: "email", code: "invalid_format", first_row: null }],
    },
    {
      row_number: 5,
      status: "duplicate",
      full_name: null,
      email_masked: null,
      phone_masked: null,
      employee_number: null,
      corporate_participant_id: null,
      already_in_group: null,
      differing_fields: [],
      issues: [{ field: "phone", code: "duplicate", first_row: 2 }],
    },
  ],
  ...o,
});

const berkasCsv = (isi = "nama,email\r\nBudi,b@contoh.co.id\r\n", nama = "peserta.csv") => new File([isi], nama, { type: "text/csv" });

function pilih(f: File) {
  fireEvent.change(screen.getByLabelText("Pilih berkas Excel atau CSV"), { target: { files: [f] } });
}

describe("klien impor (BFF)", () => {
  test("pratinjau POST text/csv + CSRF + no-store ke BFF, grup di query; konfirmasi membawa ID, sidik, dan grup", async () => {
    const panggil: Request[] = [];
    const fetchUji = vi.fn((input: string, init?: RequestInit) => {
      panggil.push(new Request(new URL(input, "https://korporat.contoh.invalid"), init));
      const konfirmasi = input.includes("participant-imports");
      return Promise.resolve(
        new Response(
          JSON.stringify({
            metadata: { rc: "0000", message: "Berhasil" },
            data: konfirmasi
              ? { participant_import_id: ID1, participant_group_id: GID, counts: pratinjau().counts, created_at: "2026-12-08T03:00:00Z" }
              : pratinjau(),
          }),
          { status: konfirmasi ? 201 : 200, headers: { "content-type": "application/json" } },
        ),
      );
    });
    const k = buatKlienImpor("token-csrf", { fetch: fetchUji as unknown as typeof fetch });
    const f = berkasCsv();
    const p = await k.pratinjau(f, GID);
    expect(p.ok && p.data.preview_version).toBe(VERSI);
    const c = await k.konfirmasi(f, { id: ID1, versi: VERSI, grupId: GID });
    expect(c.ok && c.data.baru).toBe(true);
    const [r1, r2] = panggil;
    if (r1 === undefined || r2 === undefined) throw new Error("dua panggilan");
    expect(r1.method).toBe("POST");
    expect(new URL(r1.url).pathname).toBe("/bff/v1/corporate/participant-import-previews");
    expect(new URL(r1.url).searchParams.get("participant_group_id")).toBe(GID);
    expect(r1.headers.get("content-type")).toBe("text/csv; charset=utf-8");
    expect(r1.headers.get("x-csrf-token")).toBe("token-csrf");
    expect(r1.cache).toBe("no-store");
    expect(await r1.text()).toBe("nama,email\r\nBudi,b@contoh.co.id\r\n");
    const q = new URL(r2.url).searchParams;
    expect(new URL(r2.url).pathname).toBe("/bff/v1/corporate/participant-imports");
    expect([q.get("participant_import_id"), q.get("preview_version"), q.get("participant_group_id")]).toEqual([ID1, VERSI, GID]);
  });

  test("berkas XLSX dikirim dengan jenis media XLSX dari isi berkas (tanda tangan ZIP), bukan dari nama", async () => {
    const jenis: (string | null)[] = [];
    const fetchUji = vi.fn((input: string, init?: RequestInit) => {
      jenis.push(new Request(new URL(input, "https://korporat.contoh.invalid"), init).headers.get("content-type"));
      return Promise.resolve(new Response(JSON.stringify({ metadata: { rc: "0000", message: "Berhasil" }, data: pratinjau() }), { status: 200 }));
    });
    const k = buatKlienImpor("c", { fetch: fetchUji as unknown as typeof fetch });
    const zip = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0x14, 0x00]);
    await k.pratinjau(new File([zip], "peserta.csv"), null);
    await k.pratinjau(new File(["nama\r\n"], "peserta.xlsx"), null);
    await k.pratinjau(new File(["PK"], "pendek.xlsx"), null);
    expect(jenis).toEqual([JENIS_XLSX, "text/csv; charset=utf-8", "text/csv; charset=utf-8"]);
  });

  test("negatif: galat berkas 422 memakai pesan dan kode isian file; 3132/3006/404/413/415 dari kode; jaringan putus 503", async () => {
    const g = galatImpor(422, amplopGalat(RC.dataTidakValid, [{ field: "file", code: "malformed", message: "Berkas rusak di baris 7: tanda kutip atau akhir baris tidak sah" }]));
    expect([g.status, g.kodeBerkas, g.pesan]).toEqual([422, "malformed", "Berkas rusak di baris 7: tanda kutip atau akhir baris tidak sah"]);
    expect(galatImpor(409, amplopGalat(RC.imporPesertaBerubah)).pesan).toMatch(/berubah sejak pratinjau/);
    expect(galatImpor(409, amplopGalat(RC.kunciIdempotensiDipakai)).pesan).toMatch(/sudah tercatat/);
    expect(galatImpor(404, amplopGalat(RC.tidakDitemukan)).pesan).toMatch(/Grup tujuan tidak ditemukan/);
    expect(galatImpor(413, amplopGalat("1005")).pesan).toMatch(/lebih dari 2 MB/);
    expect(galatImpor(415, amplopGalat(RC.jenisBerkasTidakDidukung)).pesan).toMatch(/\.xls lama/);
    const putus = buatKlienImpor("c", { fetch: (() => Promise.reject(new TypeError("putus"))) as unknown as typeof fetch });
    const r = await putus.pratinjau(berkasCsv(), null);
    expect(r.ok ? 0 : r.status).toBe(503);
  });
});

describe("model impor", () => {
  test("pemeriksaan berkas di browser: XLSX dan CSV diterima; XLS lama, bermakro, jenis lain, kosong, lebih dari 2 MB ditolak", () => {
    expect(periksaBerkas({ name: "Data.XLSX", size: 10 })).toBeNull();
    expect(periksaBerkas({ name: "data.xls", size: 10 })).toMatch(/Excel lama/);
    expect(periksaBerkas({ name: "data.XLSM", size: 10 })).toMatch(/bermakro/);
    expect(periksaBerkas({ name: "data.xlsb", size: 10 })).toMatch(/bermakro atau biner/);
    expect(periksaBerkas({ name: "data.txt", size: 10 })).toMatch(/\.xlsx atau \.csv/);
    expect(periksaBerkas({ name: "data.xlsx", size: 2_097_153 })).toMatch(/2 MB/);
    expect(periksaBerkas({ name: "data.csv", size: 0 })).toMatch(/kosong/);
    expect(periksaBerkas({ name: "data.csv", size: 2_097_153 })).toMatch(/2 MB/);
    expect(periksaBerkas({ name: "data.csv", size: 2_097_152 })).toBeNull();
  });

  test("teks galat baris dari kode saja; beda data tersimpan disebut tanpa nilai", () => {
    expect(teksGalatBaris("email", "invalid_format", null)).toBe("Email formatnya tidak sesuai");
    expect(teksGalatBaris("phone", "duplicate", 2)).toBe("Nomor HP sama dengan baris 2");
    expect(teksGalatBaris("contact", "required", null)).toBe("Email atau nomor HP wajib diisi salah satu");
    expect(teksGalatBaris("row", "matches_multiple", null)).toMatch(/peserta tersimpan yang berbeda/);
    expect(teksGalatBaris("x", "y", null)).toBe("Isian tidak valid");
    // US-1907 AC13 (`[USER]` 18 tahun), TD-589/TD-622 (jebakan Excel): kalimat dari kode, tanpa isi sel.
    expect(teksGalatBaris("birth_date", "underage", null)).toBe("Peserta di bawah 18 tahun belum dapat diimpor");
    expect(teksGalatBaris("phone", "number_cell", null)).toMatch(/format kolom nomor_hp sebagai Teks/i);
    expect(teksGalatBaris("birth_date", "number_cell", null)).toMatch(/sebagai Tanggal/);
    expect(teksGalatBaris("employee_number", "number_precision", null)).toBe(
      "Nomor induk karyawan lebih dari 15 digit sehingga Excel mengubah digit terakhirnya. Format kolomnya sebagai Teks, lalu ketik ulang",
    );
    expect(teksBeda(["full_name", "phone"])).toBe("Berbeda dari data tersimpan (nama, nomor HP); data tersimpan tidak diubah");
    expect(teksBeda([])).toBeNull();
  });

  test("templat: BOM UTF-8, header persis yang dikenali server, diunduh lewat URL Blob", async () => {
    expect(TEMPLAT_CSV.startsWith("﻿nama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan\r\n")).toBe(true);
    const buat = vi.fn<(b: Blob) => string>(() => "blob:uji");
    const cabut = vi.fn();
    Object.assign(URL, { createObjectURL: buat, revokeObjectURL: cabut });
    const klik = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);
    unduhTemplat();
    expect(klik).toHaveBeenCalledTimes(1);
    const blob = buat.mock.calls[0]?.[0];
    expect(blob?.type).toBe("text/csv;charset=utf-8");
    await waitFor(() => {
      expect(cabut).toHaveBeenCalledWith("blob:uji");
    });
  });
});

describe("ImporPeserta (US-1907)", () => {
  test("alur: pilih berkas + grup → ringkasan dan galat per baris tanpa isi sel → konfirmasi → selesai", async () => {
    const pratinjauFn = vi.fn<KlienImpor["pratinjau"]>(() =>
      ok(pratinjau({ participant_group_id: GID, counts: { ...pratinjau().counts, added_to_group_count: 2 } })),
    );
    const konfirmasiFn = vi.fn<KlienImpor["konfirmasi"]>(() =>
      ok({
        hasil: { participant_import_id: ID1, participant_group_id: GID, counts: { ...pratinjau().counts, added_to_group_count: 2 }, created_at: "2026-12-08T03:00:00Z" },
        baru: true,
      }),
    );
    const klien: KlienImpor = { pratinjau: pratinjauFn, konfirmasi: konfirmasiFn };
    const { container } = render(<ImporPeserta csrfToken="c" klien={klien} klienGrup={klienGrup()} buatId={() => ID1} />, dalamMain);
    expect(screen.getAllByRole("heading", { level: 1 }).map((h) => h.textContent)).toEqual(["Impor peserta"]);
    expect(screen.getByRole("button", { name: "Unduh templat CSV" })).toBeTruthy();
    const kolom = screen.getByRole("complementary", { name: "Kolom di berkas" });
    expect(within(kolom).getByText("nomor_induk_karyawan")).toBeTruthy();
    // TD-742 (a): nomor induk berawalan 0 kehilangan nol bila sel Excel berformat angka; panduan menyarankan format Teks.
    expect(kolom.textContent).toContain("format kolom ini sebagai Teks di Excel agar angka 0 di depan tidak hilang");
    await waitFor(() => {
      expect(screen.getByLabelText<HTMLButtonElement>("Masukkan ke grup (opsional)").disabled).toBe(false);
    });
    expect(await pelanggaranA11y(container)).toEqual([]);

    const f = berkasCsv();
    pilih(f);
    expect(screen.getByText("peserta.csv")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Masukkan ke grup (opsional)"));
    fireEvent.click(screen.getByRole("option", { name: "Divisi Gudang" }));
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByRole("heading", { name: "Periksa hasil" });
    expect(pratinjauFn).toHaveBeenCalledWith(f, GID);

    const ringkas = screen.getByRole("list", { name: "Ringkasan hasil pemeriksaan" });
    const angkaUbin = within(ringkas).getAllByRole("listitem").map((li) => li.textContent);
    expect(angkaUbin[0]).toMatch(/Peserta baru1/);
    expect(angkaUbin[1]).toMatch(/Sudah terdaftar1/);
    expect(angkaUbin[2]).toMatch(/Perlu diperbaiki1/);
    expect(angkaUbin[3]).toMatch(/Ganda1/);
    expect(screen.getByText(/akan dimasukkan ke grup/).textContent).toMatch(/2 peserta akan dimasukkan ke grup Divisi Gudang/);
    expect(screen.getByText(/Kolom NIK belum dapat diisi/).textContent).toMatch(/1 kolom lain tidak dikenali/);
    const tabel = screen.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" });
    const baris = within(tabel).getAllByRole("row").slice(1);
    expect(baris.map((r) => within(r).getAllByRole("cell")[1]?.textContent)).toEqual([
      "✓Peserta baru",
      "●Sudah terdaftar",
      "✕Perlu diperbaiki",
      "!Ganda",
    ]);
    expect(baris[1]?.textContent).toMatch(/Berbeda dari data tersimpan \(nama\); data tersimpan tidak diubah/);
    expect(baris[2]?.textContent).toMatch(/Email formatnya tidak sesuai/);
    expect(baris[3]?.textContent).toMatch(/Nomor HP sama dengan baris 2/);
    expect(await pelanggaranA11y(container)).toEqual([]);

    // Saring "Tidak diimpor" hanya baris galat dan ganda.
    fireEvent.click(screen.getByRole("button", { name: /Tidak diimpor/ }));
    expect(within(tabel).getAllByRole("row")).toHaveLength(3);

    fireEvent.click(screen.getByRole("button", { name: "Impor 1 peserta baru" }));
    await screen.findByRole("heading", { name: "Impor selesai" });
    expect(konfirmasiFn).toHaveBeenCalledWith(f, { id: ID1, versi: VERSI, grupId: GID });
    expect(screen.getByText(/1 peserta baru ditambahkan/).textContent).toMatch(/2 peserta dimasukkan ke grup Divisi Gudang/);
    expect(screen.getByRole("link", { name: "Lihat anggota grup" }).getAttribute("href")).toBe(`/peserta/grup/${GID}`);
    expect(window.localStorage.length + window.sessionStorage.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Impor berkas lain" }));
    await screen.findByRole("heading", { name: "Pilih berkas peserta" });
  });

  test("negatif: tanpa berkas atau berkas Excel lama tidak dikirim; galat berkas server ditampilkan di langkah 1", async () => {
    const pratinjauFn = vi.fn<KlienImpor["pratinjau"]>(() =>
      Promise.resolve(galatImpor(422, amplopGalat(RC.dataTidakValid, [{ field: "file", code: "header_not_recognized", message: "Baris pertama harus berisi kolom nama. Pakai templat" }]))),
    );
    render(<ImporPeserta csrfToken="c" klien={{ pratinjau: pratinjauFn, konfirmasi: tidakDipakai }} klienGrup={klienGrup([])} />, dalamMain);
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    expect((await screen.findByRole("alert")).textContent).toBe("Pilih berkas Excel (.xlsx) atau CSV berisi data peserta.");
    pilih(new File(["\xD0\xCF"], "peserta.xls"));
    expect(screen.getByRole("alert").textContent).toMatch(/Excel lama/);
    expect(screen.getByLabelText("Pilih berkas Excel atau CSV").getAttribute("aria-invalid")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    expect(pratinjauFn).not.toHaveBeenCalled();
    pilih(berkasCsv("kolom1\r\nx\r\n"));
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByText("Baris pertama harus berisi kolom nama. Pakai templat");
    expect(screen.getByRole("heading", { name: "Pilih berkas peserta" })).toBeTruthy();
  });

  test("negatif: tanpa perubahan = tombol impor nonaktif dengan alasan tertulis", async () => {
    const semuaSudah = pratinjau({
      counts: { row_count: 1, new_count: 0, matched_count: 1, added_to_group_count: 0, invalid_count: 0, duplicate_count: 0 },
      discarded_columns: [],
      nik_column_discarded: false,
      rows: pratinjau().rows.slice(1, 2),
    });
    render(<ImporPeserta csrfToken="c" klien={{ pratinjau: () => ok(semuaSudah), konfirmasi: tidakDipakai }} klienGrup={klienGrup([])} />, dalamMain);
    pilih(berkasCsv());
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByRole("heading", { name: "Periksa hasil" });
    const tombol = screen.getByRole("button", { name: "Impor peserta" });
    expect((tombol as HTMLButtonElement).disabled).toBe(true);
    expect(tombol.getAttribute("aria-describedby")).toBe("alasan-tanpa-efek");
    expect(screen.getByText("Tidak ada peserta baru atau anggota grup baru di berkas ini.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Tidak diimpor/ })).toBeNull();
  });

  test("negatif: 3132 saat konfirmasi memuat pratinjau baru dengan ID impor baru, lalu konfirmasi memakai sidik baru", async () => {
    const pratinjauFn = vi
      .fn<KlienImpor["pratinjau"]>(() => ok(pratinjau()))
      .mockImplementationOnce(() => ok(pratinjau()))
      .mockImplementationOnce(() => ok(pratinjau({ preview_version: VERSI2 })));
    const konfirmasiFn = vi
      .fn<KlienImpor["konfirmasi"]>(() =>
        ok({ hasil: { participant_import_id: ID2, participant_group_id: null, counts: pratinjau().counts, created_at: "2026-12-08T03:00:00Z" }, baru: true }),
      )
      .mockImplementationOnce(() => Promise.resolve(galatImpor(409, amplopGalat(RC.imporPesertaBerubah))));
    const id = vi.fn(() => ID1).mockReturnValueOnce(ID1).mockReturnValueOnce(ID2);
    render(<ImporPeserta csrfToken="c" klien={{ pratinjau: pratinjauFn, konfirmasi: konfirmasiFn }} klienGrup={klienGrup([])} buatId={id} />, dalamMain);
    pilih(berkasCsv());
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByRole("heading", { name: "Periksa hasil" });
    fireEvent.click(screen.getByRole("button", { name: "Impor 1 peserta baru" }));
    await screen.findByText("Pratinjau diperbarui");
    expect(pratinjauFn).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("heading", { name: "Periksa hasil" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Impor 1 peserta baru" }));
    await screen.findByRole("heading", { name: "Impor selesai" });
    expect(konfirmasiFn.mock.calls.map((c) => [c[1].id, c[1].versi])).toEqual([
      [ID1, VERSI],
      [ID2, VERSI2],
    ]);
  });

  test("negatif: grup tujuan hilang (404) saat konfirmasi kembali ke langkah 1 tanpa grup; 401 ke layar akses", async () => {
    const konfirmasiFn = vi.fn(() => Promise.resolve(galatImpor(404, amplopGalat(RC.tidakDitemukan))));
    render(
      <ImporPeserta csrfToken="c" klien={{ pratinjau: () => ok(pratinjau({ participant_group_id: GID })), konfirmasi: konfirmasiFn }} klienGrup={klienGrup()} />,
      dalamMain,
    );
    await waitFor(() => {
      expect(screen.getByLabelText<HTMLButtonElement>("Masukkan ke grup (opsional)").disabled).toBe(false);
    });
    pilih(berkasCsv());
    fireEvent.click(screen.getByLabelText("Masukkan ke grup (opsional)"));
    fireEvent.click(screen.getByRole("option", { name: "Divisi Gudang" }));
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByRole("heading", { name: "Periksa hasil" });
    fireEvent.click(screen.getByRole("button", { name: "Impor 1 peserta baru" }));
    await screen.findByRole("heading", { name: "Pilih berkas peserta" });
    expect(screen.getByText(/Grup tujuan tidak ditemukan/)).toBeTruthy();
    expect(screen.getByLabelText("Masukkan ke grup (opsional)").textContent).toBe("Tanpa grup");
    cleanup();

    const arahkan = vi.fn();
    render(
      <ImporPeserta
        csrfToken="c"
        klien={{ pratinjau: () => Promise.resolve(galatImpor(401, amplopGalat(RC.belumLogin))), konfirmasi: tidakDipakai }}
        klienGrup={klienGrup([])}
        arahkan={arahkan}
      />,
      dalamMain,
    );
    pilih(berkasCsv());
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalled();
    });
  });
});
