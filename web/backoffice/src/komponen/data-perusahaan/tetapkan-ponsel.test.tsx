// TD-1700: tabel pilihan HR (radio) di formulir Tetapkan Super Admin HR, ponsel 390 px. Berkas terpisah dari
// data-perusahaan.test.tsx supaya tidak bertabrakan dengan perubahan PanelDataPerusahaan (TD-1540/TD-1542).
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { KlienDataPerusahaan } from "../../lib/data-perusahaan/klien.ts";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { FormTetapkanSuperAdmin } from "./FormTetapkanSuperAdmin.tsx";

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

const PT = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const HR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";
const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));

const klien: KlienDataPerusahaan = {
  antrean: tidakDipakai,
  alasanTolak: tidakDipakai,
  detail: tidakDipakai,
  dokumenUrl: tidakDipakai,
  setujui: tidakDipakai,
  tolak: tidakDipakai,
  tetapkan: tidakDipakai,
  cariPerusahaan: () => ok([{ corporate_client_id: PT, legal_name: "PT Sintetis Sejahtera", status: "active" as const }]),
  daftarHr: () =>
    ok({
      company: { corporate_client_id: PT, legal_name: "PT Sintetis Sejahtera", status: "active" as const },
      active_super_admins: 1,
      members: [
        { corporate_member_id: "m-sa", display_name: "Budi Admin", email_masked: "b***@contoh.co.id", role: "super_admin" as const, account_active: true },
        { corporate_member_id: HR, display_name: "Sari HR", email_masked: "s***@contoh.co.id", role: "hr" as const, account_active: true },
        { corporate_member_id: "m-non", display_name: "Tono", email_masked: "t***@contoh.co.id", role: "hr" as const, account_active: false },
      ],
    }),
};

// trace: TD-1700 (tabel pilihan HR di ponsel 390 px)
describe("tabel pilihan HR di ponsel", () => {
  test("Pilih dan Nama tetap; email, peran, dan akun berlabel di bawah nama; nama tetap label radio", async () => {
    const { container } = render(<FormTetapkanSuperAdmin api={klien} onBatal={vi.fn()} onSelesai={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("NIB perusahaan"), { target: { value: "9120000000001" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari perusahaan" }));
    fireEvent.click(await screen.findByRole("button", { name: /Pilih/ }));
    const tabel = await screen.findByRole("table", { name: "HR perusahaan" });
    periksaTabelRingkas(tabel, { tetap: ["Pilih", "Nama"], sembunyi: ["Email", "Peran", "Akun"], label: ["Email", "Peran", "Akun"] });
    const [sa, hr, non] = [...tabel.querySelectorAll("tbody tr")].map((b) => b.querySelector(".rs-ringkas-ponsel")?.textContent ?? "");
    expect(sa).toBe("Emailb***@contoh.co.idPeranSuper Admin HRAkunAktif");
    expect(hr).toBe("Emails***@contoh.co.idPeranHRAkunAktif");
    expect(non).toContain("AkunBelum aktif atau nonaktif");
    // Negatif: Super Admin dan akun nonaktif tetap tidak dapat dipilih; memilih lewat nama (label) tetap berfungsi.
    expect(within(tabel).getByLabelText<HTMLInputElement>("Budi Admin").disabled).toBe(true);
    expect(within(tabel).getByLabelText<HTMLInputElement>("Tono").disabled).toBe(true);
    fireEvent.click(within(tabel).getByText("Sari HR"));
    expect(within(tabel).getByLabelText<HTMLInputElement>("Sari HR").checked).toBe(true);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
