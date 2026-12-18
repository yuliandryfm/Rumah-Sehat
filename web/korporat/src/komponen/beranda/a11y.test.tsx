import { cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { KlienBeranda, RingkasanBeranda } from "../../lib/beranda/klien.ts";
import { galat } from "../../lib/hr/klien.ts";
import type { KlienVerifikasi, Muatan, Ringkasan } from "../../lib/verifikasi/klien.ts";
import { KerangkaKorporat } from "../KerangkaKorporat.tsx";
import { Beranda } from "./Beranda.tsx";

vi.mock("next/navigation", () => ({ usePathname: () => "/" }));

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

/** Pola `verifikasi/a11y.test.tsx`: axe WCAG 2.x A/AA; kontras diperiksa `pnpm kontras` (jsdom tanpa gaya). */
async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dok = (a: boolean, b: boolean, c: boolean): Ringkasan["documents"] => [
  { kind: "nib", uploaded: a, uploaded_at: a ? "2027-03-01T01:00:00Z" : null },
  { kind: "npwp", uploaded: b, uploaded_at: b ? "2027-03-01T01:00:00Z" : null },
  { kind: "authority_proof", uploaded: c, uploaded_at: c ? "2027-03-01T01:00:00Z" : null },
];
const ringkasan = (o: Partial<Ringkasan>): Ringkasan => ({
  status: "pending_verification",
  submission_round: 1,
  complete: false,
  rejection_reason: null,
  company: { legal_name: "PT Contoh Sintetis", nib: "1234567890123", npwp: "0123456789012345", office_address: "Jl. Contoh No. 1", office_phone: "021-0000000", submitted_at: "2027-03-01T01:15:00Z" },
  documents: dok(false, false, false),
  ...o,
});

const tak = () => Promise.reject(new Error("tidak dipakai"));
const klien = (muat: KlienVerifikasi["muat"]): KlienVerifikasi => ({ muat, unggah: tak, urlUnduh: tak, ajukanUlang: tak, koreksiDanAjukanUlang: tak });
const ok = (m: Muatan) => () => Promise.resolve({ ok: true as const, data: m });
const gagal = (status: number) => () => Promise.resolve(galat(status, {}));

const RINGKASAN: RingkasanBeranda = {
  as_of_date: "2026-12-07",
  unpaid_invoices: {
    count: 1,
    total_idr: 18_315_000,
    overdue_count: 1,
    nearest_due_date: "2026-12-04",
    items: [
      {
        b2b_invoice_id: "019b0000-0000-7000-8000-000000000001",
        invoice_number: "INV-RS-2026-000101",
        corporate_order_id: "019b0000-0000-7000-8000-0000000000a1",
        service_name: "Paket MCU dasar",
        due_date: "2026-12-04",
        total_idr: 18_315_000,
        status: "overdue",
      },
    ],
  },
  orders: { awaiting_payment: 1, paid_awaiting_schedule: 0, scheduled: 0, completed: 0, cancelled: 0, closed_manually: 0 },
  order_value_this_year: { year: 2026, total_idr: 18_315_000 },
  participants: { active_count: 25, group_count: 1 },
  hr_team: { active_count: 2 },
  upcoming_schedules: {
    count: 1,
    items: [
      {
        corporate_order_id: "019b0000-0000-7000-8000-0000000000b1",
        service_name: "MCU Lengkap Eksekutif",
        package_kind: "mass_mcu" as const,
        partner_name: "Klinik Pratama Contoh Sudirman",
        location_kind: "onsite" as const,
        participant_count: 40,
        starts_at: "2026-12-14T01:00:00Z",
        time_zone: "Asia/Jakarta",
      },
    ],
  },
};
const dasbor = (kosong: boolean): KlienBeranda => ({
  saya: () => Promise.resolve({ ok: true as const, data: { company: { legal_name: "PT Contoh Sintetis", status: "active" as const }, hr: { full_name: "Rina Kusuma", member_role: "super_admin" as const } } }),
  ringkasan: () =>
    Promise.resolve({
      ok: true as const,
      data: kosong ? { ...RINGKASAN, unpaid_invoices: { count: 0, total_idr: 0, overdue_count: 0, nearest_due_date: null, items: [] }, orders: { ...RINGKASAN.orders, awaiting_payment: 0 } } : RINGKASAN,
    }),
  pesananTerbaru: () =>
    Promise.resolve({
      ok: true as const,
      data: kosong
        ? []
        : [
            {
              corporate_order_id: "019b0000-0000-7000-8000-0000000000a1",
              created_at: "2026-12-01T03:00:00Z",
              status: "awaiting_payment" as const,
              service_name: "Paket MCU dasar",
              package_kind: "mass_mcu" as const,
              partner_name: "Klinik Sehat Sentosa",
              location_kind: "partner_site" as const,
              participant_count: 25,
            },
          ],
    }),
});

describe("Dasbor Beranda perusahaan Aktif dalam kerangka: aksesibilitas", () => {
  test.each([
    ["dengan data", false, "INV-RS-2026-000101"],
    ["kosong", true, "Tidak ada invoice yang perlu dibayar"],
  ] as const)("%s: tanpa pelanggaran; kartu perusahaan dan identitas HR dari /me", async (_n, kosong, tunggu) => {
    const k = dasbor(kosong);
    const { container } = render(
      <KerangkaKorporat csrfToken="t" klienSaya={k}>
        <Beranda csrfToken="t" klien={klien(ok({ jenis: "aktif" }))} klienBeranda={k} />
      </KerangkaKorporat>,
    );
    await screen.findAllByText(tunggu);
    await screen.findByText("Rina Kusuma");
    expect(await pelanggaranA11y(container)).toEqual([]);
    expect(container.querySelector(".kp-perusahaan")?.textContent).toMatch(/^PT Contoh Sintetis.*Aktif$/);
  });
});

describe("Beranda dalam kerangka member area: aksesibilitas", () => {
  test.each([
    ["Ditolak", ok({ jenis: "dokumen", ringkasan: ringkasan({ status: "rejected", complete: true, rejection_reason: "nib_document_invalid", documents: dok(true, true, true) }) }), "heading"],
    ["dokumen belum lengkap", ok({ jenis: "dokumen", ringkasan: ringkasan({ documents: dok(true, false, false) }) }), "heading"],
    ["galat 503", gagal(503), "alert"],
    ["galat 403", gagal(403), "alert"],
  ] as const)("%s: tanpa pelanggaran; semua item menu tautan (tanpa 'segera hadir' sejak CR-051 P2)", async (_n, muat, tunggu) => {
    const { container } = render(
      <KerangkaKorporat csrfToken="t">
        <Beranda csrfToken="t" klien={klien(muat)} />
      </KerangkaKorporat>,
    );
    if (tunggu === "heading") await screen.findByRole("heading", { level: 2 });
    else await screen.findByRole("alert");
    expect(await pelanggaranA11y(container)).toEqual([]);
    expect(container.querySelectorAll("nav .kp-nonaktif")).toHaveLength(0);
    expect(container.querySelectorAll('nav[aria-label="Menu"] a')).toHaveLength(6); // lima menu CR-039 + Profil perusahaan (CR-054)
  });
});
