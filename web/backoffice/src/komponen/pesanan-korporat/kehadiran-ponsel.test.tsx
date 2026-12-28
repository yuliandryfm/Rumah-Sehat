// TD-1700: tabel isian kehadiran peserta di ponsel 390 px. Berkas terpisah dari pesanan-korporat.test.tsx supaya tidak
// bertabrakan dengan perubahan tabel daftar pesanan korporat (TD-1540/TD-1542). Aturan CSS dibuktikan E2E.
import { cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test } from "vitest";
import type { DaftarKehadiran, KlienPesananKorporat } from "../../lib/pesanan-korporat/klien.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { KehadiranPesananKorporat } from "./KehadiranPesananKorporat.tsx";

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

const daftar: DaftarKehadiran = {
  counts: { total: 2, attended: 1, absent: 0, not_recorded: 1 },
  recordable: true,
  items: [
    {
      participant_ref: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31",
      full_name: "Andi Pratama",
      birth_date: "1990-04-12",
      employee_number: "EMP-001",
      attendance_status: "attended",
      recorded_by: "partner",
      identity_confirmed: true,
      recorded_at: "2027-01-20T02:15:00Z",
    },
    {
      participant_ref: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a32",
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
};

const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien: KlienPesananKorporat = {
  daftar: tidakDipakai,
  detail: tidakDipakai,
  jadwalkan: tidakDipakai,
  kehadiran: () => Promise.resolve({ ok: true as const, data: daftar }),
  catatKehadiran: tidakDipakai,
  catatRingkasan: tidakDipakai,
  ubahJadwal: tidakDipakai,
};

// trace: TD-1700 (tabel isian kehadiran di ponsel 390 px)
describe("tabel kehadiran peserta di ponsel", () => {
  test("Peserta, Tercatat, dan Catat kehadiran tetap; nomor induk berlabel; pilihan berlabel tampak dan terhubung", async () => {
    const { container } = render(<KehadiranPesananKorporat klien={klien} pesananId={ID} />);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    expect(tabel.classList.contains("bo-tabel-isian")).toBe(true);
    periksaTabelRingkas(tabel, {
      tetap: ["Peserta", "Tercatat", "Catat kehadiran"],
      sembunyi: ["Nomor induk karyawan"],
      label: ["Nomor induk karyawan"],
      aksiBawah: true,
    });
    const [andi, bunga] = [...tabel.querySelectorAll("tbody tr")];
    expect(andi?.querySelector(".rs-ringkas-ponsel")?.textContent).toBe("Nomor induk karyawanEMP-001");
    // Negatif: tanpa nomor induk ditandai strip, bukan butir kosong.
    expect(bunga?.querySelector(".rs-ringkas-ponsel")?.textContent).toBe("Nomor induk karyawan-");
    // Label tampak ponsel terhubung ke pilihan dan termuat di awal nama aksesibelnya (WCAG 2.5.3).
    const pilih = screen.getByRole("combobox", { name: "Kehadiran Andi Pratama" });
    const label = andi?.querySelector<HTMLLabelElement>("label.bo-label-ponsel");
    expect(label?.htmlFor).toBe(pilih.id);
    expect(pilih.getAttribute("aria-label")?.startsWith(label?.textContent.trim() ?? "-")).toBe(true);
    expect(andi?.querySelector(".rs-sel-status .rs-badge")?.textContent).toContain("Hadir");
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
