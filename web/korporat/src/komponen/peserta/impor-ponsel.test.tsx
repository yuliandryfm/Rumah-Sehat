// TD-1120: hasil per baris impor di ponsel (<600 px). Kolom sekunder berkelas `rs-kol-lebar` (disembunyikan CSS di
// ponsel), sedangkan sel Nama memuat status, keterangan, email, dan nomor HP berlabel (dl) sehingga alasan penolakan
// tetap terbaca tanpa gulir menyamping. jsdom tidak menerapkan media query: yang diuji struktur dan isinya.
import type React from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test } from "vitest";
import type { Grup, HalamanApi, KlienGrup } from "../../lib/grup/klien.ts";
import type { KlienImpor, PratinjauImpor } from "../../lib/impor/klien.ts";
import { ImporPeserta } from "./ImporPeserta.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(() => {
  cleanup();
});

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const grup: Grup = {
  corporate_participant_group_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
  name: "Divisi Gudang",
  member_count: 0,
  version: 1,
  created_at: "2026-12-07T03:00:00Z",
  updated_at: "2026-12-07T03:00:00Z",
};
const klienGrup: KlienGrup = {
  daftar: () => ok<HalamanApi<Grup>>({ items: [grup], hasMore: false, nextCursor: null }),
  detail: tidakDipakai,
  buat: tidakDipakai,
  gantiNama: tidakDipakai,
  hapus: tidakDipakai,
  anggota: tidakDipakai,
  tambahAnggota: tidakDipakai,
  keluarkanAnggota: tidakDipakai,
};

const kosong = { employee_number: null, corporate_participant_id: null, already_in_group: null, differing_fields: [] as string[] };
const pratinjau: PratinjauImpor = {
  preview_version: "a".repeat(64),
  participant_group_id: null,
  counts: { row_count: 2, new_count: 1, matched_count: 0, added_to_group_count: 0, invalid_count: 1, duplicate_count: 0 },
  discarded_columns: [],
  nik_column_discarded: false,
  rows: [
    { ...kosong, row_number: 2, status: "new", full_name: "Rudi Hermawan", email_masked: "r***@contoh.co.id", phone_masked: "****9001", issues: [] },
    {
      ...kosong,
      row_number: 3,
      status: "invalid",
      full_name: "Sari Wulandari",
      email_masked: null,
      phone_masked: null,
      issues: [{ field: "email", code: "invalid_format", first_row: null }],
    },
  ],
};

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

describe("hasil per baris impor di ponsel (TD-1120)", () => {
  test("kolom sekunder ditandai rs-kol-lebar; sel Nama memuat status, keterangan, email, dan nomor HP berlabel", async () => {
    const klien: KlienImpor = { pratinjau: () => ok(pratinjau), konfirmasi: tidakDipakai };
    const { container } = render(<ImporPeserta csrfToken="c" klien={klien} klienGrup={klienGrup} buatId={() => "x"} />, dalamMain);
    fireEvent.change(screen.getByLabelText("Pilih berkas Excel atau CSV"), {
      target: { files: [new File(["nama,email\r\nSari,bukan\r\n"], "peserta.csv", { type: "text/csv" })] },
    });
    fireEvent.click(screen.getByRole("button", { name: /Periksa berkas/ }));
    await screen.findByRole("heading", { name: "Periksa hasil" });
    const tabel = screen.getByRole("table", { name: "Hasil pemeriksaan per baris berkas" });
    expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
    // Hanya Baris dan Nama yang tetap tampil di ponsel; desktop tetap enam kolom dengan urutan yang sama.
    const kepala = within(tabel).getAllByRole("columnheader");
    expect(kepala.map((h) => h.textContent)).toEqual(["Baris", "Status", "Nama", "Email", "Nomor HP", "Keterangan"]);
    expect(kepala.filter((h) => !h.classList.contains("rs-kol-lebar")).map((h) => h.textContent)).toEqual(["Baris", "Nama"]);

    const [, baru, galat] = within(tabel).getAllByRole("row");
    if (baru === undefined || galat === undefined) throw new Error("baris hasil tidak lengkap");
    const selNama = (r: HTMLElement): HTMLElement => {
      const sel = within(r).getAllByRole("cell")[2];
      if (sel === undefined) throw new Error("sel Nama tidak ada");
      return sel;
    };
    const pasangan = (sel: HTMLElement) =>
      [...sel.querySelectorAll(".rs-ringkas-ponsel > div")].map((d) => `${d.querySelector("dt")?.textContent ?? ""}=${d.querySelector("dd")?.textContent ?? ""}`);
    expect(pasangan(selNama(galat))).toEqual(["Status=✕Perlu diperbaiki", "Keterangan=Email formatnya tidak sesuai", "Email=-", "Nomor HP=-"]);
    // Baris tanpa keterangan tidak menampilkan label Keterangan kosong di ponsel.
    expect(pasangan(selNama(baru))).toEqual(["Status=✓Peserta baru", "Email=r***@contoh.co.id", "Nomor HP=****9001"]);
    // Sel yang disembunyikan di ponsel tetap berisi data untuk desktop.
    const selGalat = within(galat).getAllByRole("cell");
    expect(selGalat.filter((s) => s.classList.contains("rs-kol-lebar")).map((s) => s.textContent)).toEqual([
      "✕Perlu diperbaiki",
      "-",
      "-",
      "Email formatnya tidak sesuai",
    ]);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
