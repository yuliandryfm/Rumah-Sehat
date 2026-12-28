// TD-1360 (dari US-1908 HR): ringkasan jumlah status undangan sebagai chip saringan di tab Peserta pesanan, "Perlu
// tindakan" pertama, saringan dikirim ke server (bukan disaring di halaman yang sedang tampil).
import { RC } from "@rs/api-client";
import { amplop } from "@rs/api-client/testing";
import type React from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  bacaRingkasanUndangan,
  buatKlienPesanan,
  type DetailPesanan,
  type HalamanPesertaPesanan,
  type KlienPesanan,
  type PesertaPesanan as Peserta,
  type RingkasanUndangan,
  type SaringanUndangan,
} from "../../lib/pesanan/klien.ts";
import { chipUndangan, geserRingkasan, jumlahSaringan, labelSaringan } from "../../lib/pesanan/undangan.ts";
import { PesertaPesanan } from "./PesertaPesanan.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const dalamMain = { wrapper: ({ children }: { children: React.ReactNode }) => <main>{children}</main> };

const PESANAN = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const P1 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d01";
const P2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d02";
const P3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d03";

const RINGKASAN: RingkasanUndangan = {
  total: 6,
  needs_action: 3,
  not_sent: 0,
  no_email: 1,
  queued: 0,
  sent: 1,
  expired: 1,
  send_failed: 2,
  accepted: 1,
  declined: 0,
  cancelled: 0,
};

const peserta = (id: string, nama: string, status: Peserta["invitation"]["status"], kirimUlang = true): Peserta => ({
  corporate_participant_id: id,
  full_name: nama,
  email_masked: "a***@contoh.co.id",
  phone_masked: null,
  employee_number: null,
  registered: true,
  invitation: { status, invited_at: "2026-12-07T03:00:00Z", expires_at: "2026-12-10T03:00:00Z", resend_available: kirimUlang },
});

const detail = (o: Partial<DetailPesanan> = {}): DetailPesanan => ({
  corporate_order_id: PESANAN,
  catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
  created_at: "2026-12-06T03:00:00Z",
  status: "paid_awaiting_schedule",
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  onsite_address: null,
  participant_count: 6,
  participant_selection: { kind: "all_participants", groups: [] },
  price: {
    priced_at: "2026-12-06T03:00:00Z",
    unit_price_idr: 110_000,
    min_participants: 1,
    billed_participants: 6,
    subtotal_idr: 660_000,
    tax_treatment: "taxable",
    tax_rate_bp: 1_100,
    tax_base_idr: 660_000,
    tax_idr: 72_600,
    total_idr: 732_600,
  },
  status_history: [{ status: "paid_awaiting_schedule", changed_at: "2026-12-06T03:00:00Z" }],
  schedule_changes: [],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const pesanan = (o: Partial<KlienPesanan>): KlienPesanan => ({
  daftar: tidakDipakai,
  detail: () => ok(detail()),
  ringkas: tidakDipakai,
  konfirmasi: tidakDipakai,
  pratinjau: tidakDipakai,
  peserta: tidakDipakai,
  batalkan: tidakDipakai,
  kirimUlangUndangan: tidakDipakai,
  kehadiran: tidakDipakai,
  unduhKehadiran: tidakDipakai,
  ringkasanHasil: tidakDipakai,
  ringkasanHasilPeserta: tidakDipakai,
  unduhRingkasanHasil: tidakDipakai,
  ...o,
});

const json = (status: number, badan: unknown) =>
  Promise.resolve(new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } }));

const ANDI = peserta(P1, "Andi Wijaya", "send_failed");
const CITRA = peserta(P3, "Citra Dewi", "expired");
const SEMUA = [ANDI, peserta(P2, "Budi Santoso", "accepted", false), CITRA];

/** Server tiruan: saringan diterapkan di "server" (butir dan jumlah dari RINGKASAN). */
function serverTiruan(ringkasan: RingkasanUndangan = RINGKASAN) {
  return vi.fn((_: string, _cursor?: string, saringan?: SaringanUndangan): Promise<{ ok: true; data: HalamanPesertaPesanan }> => {
    const cocok = (p: Peserta) =>
      saringan === undefined || (saringan === "needs_action" ? ["send_failed", "expired"].includes(p.invitation.status) : p.invitation.status === saringan);
    const items = SEMUA.filter(cocok);
    return ok({ items, hasMore: false, nextCursor: null, ringkasan });
  });
}

const grupChip = () => screen.getByRole("group", { name: "Saring peserta menurut status undangan" });

describe("model ringkasan undangan (TD-1360)", () => {
  test("Perlu tindakan selalu pertama, lalu Semua, lalu status berjumlah > 0; status nol hanya bila dipilih", () => {
    const chip = chipUndangan(RINGKASAN, null);
    expect(chip.map((c) => `${c.label}=${String(c.jumlah)}`)).toEqual([
      "Perlu tindakan=3",
      "Semua=6",
      "Gagal kirim=2",
      "Kedaluwarsa=1",
      "Terkirim=1",
      "Diterima=1",
      "Tanpa email=1",
    ]);
    expect(chip[0]?.tone).toBe("warning");
    expect(chip[1]?.tone).toBeNull();
    expect(chipUndangan(RINGKASAN, "declined").map((c) => c.kunci)).toContain("declined");
    const nol = { ...RINGKASAN, needs_action: 0, expired: 0, send_failed: 0, sent: 4 };
    expect(chipUndangan(nol, null)[0]).toMatchObject({ kunci: "needs_action", jumlah: 0, tone: "success" });
  });

  test("jumlah per saringan, label, dan geser ringkasan sesudah kirim ulang menghitung ulang Perlu tindakan", () => {
    expect(jumlahSaringan(RINGKASAN, null)).toBe(6);
    expect(jumlahSaringan(RINGKASAN, "needs_action")).toBe(3);
    expect(jumlahSaringan(RINGKASAN, "send_failed")).toBe(2);
    expect(labelSaringan("needs_action")).toBe("Perlu tindakan");
    expect(labelSaringan("expired")).toBe("Kedaluwarsa");
    const g = geserRingkasan(RINGKASAN, "send_failed", "queued");
    expect(g).toMatchObject({ send_failed: 1, queued: 1, needs_action: 2, total: 6 });
    expect(geserRingkasan(RINGKASAN, "sent", "sent")).toBe(RINGKASAN);
    expect(geserRingkasan({ ...RINGKASAN, queued: 0 }, "queued", "sent").queued).toBe(0);
  });

  test("klien mengirim invitation_status dan membaca invitation_counts; ringkasan rusak atau tidak ada = tanpa ringkasan", async () => {
    const f = vi.fn<(r: Request) => ReturnType<typeof json>>(() => {
      return json(200, amplop({ items: [], next_cursor: null, has_more: false, invitation_counts: RINGKASAN }));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.peserta(PESANAN, "kursor", "needs_action");
    expect(h).toMatchObject({ ok: true, data: { items: [], ringkasan: RINGKASAN } });
    const u = new URL(f.mock.calls[0]?.[0].url ?? "");
    expect(u.pathname).toBe(`/bff/v1/corporate/orders/${PESANAN}/participants`);
    expect(u.searchParams.get("invitation_status")).toBe("needs_action");
    expect(u.searchParams.get("cursor")).toBe("kursor");
    await k.peserta(PESANAN);
    expect(new URL(f.mock.calls[1]?.[0].url ?? "").searchParams.has("invitation_status")).toBe(false);

    expect(bacaRingkasanUndangan(amplop({ items: [] }))).toBeNull();
    expect(bacaRingkasanUndangan(amplop({ invitation_counts: { ...RINGKASAN, sent: -1 } }))).toBeNull();
    expect(bacaRingkasanUndangan(amplop({ invitation_counts: { ...RINGKASAN, sent: "1" } }))).toBeNull();
    const kurang = Object.fromEntries(Object.entries(RINGKASAN).filter(([k]) => k !== "accepted"));
    expect(bacaRingkasanUndangan(amplop({ invitation_counts: kurang }))).toBeNull();
  });
});

describe("Tab Peserta: ringkasan dan saringan status undangan (TD-1360)", () => {
  test("chip bersimbol dan bertulisan, Perlu tindakan pertama; klik menyaring lewat server dan menampilkan jumlah saringan", async () => {
    const api = serverTiruan();
    const { container } = render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: api })} />, dalamMain);
    expect(await screen.findByText("Andi Wijaya")).toBeTruthy();
    const chip = within(grupChip()).getAllByRole("button");
    expect(chip.map((c) => c.textContent)).toEqual([
      "!Perlu tindakan 3 peserta",
      "Semua 6 peserta",
      "✕Gagal kirim 2 peserta",
      "!Kedaluwarsa 1 peserta",
      "●Terkirim 1 peserta",
      "✓Diterima 1 peserta",
      "○Tanpa email 1 peserta",
    ]);
    // Simbol hanya hiasan untuk pembaca layar; nama tombol = teks dan jumlah.
    expect(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" })).toBeTruthy();
    expect(within(grupChip()).getByRole("button", { name: "Semua 6 peserta" }).getAttribute("aria-pressed")).toBe("true");
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.click(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" }));
    await waitFor(() => {
      expect(screen.queryByText("Budi Santoso")).toBeNull();
    });
    expect(api).toHaveBeenLastCalledWith(PESANAN, undefined, "needs_action");
    expect(screen.getByText("Andi Wijaya")).toBeTruthy();
    expect(screen.getByText("Citra Dewi")).toBeTruthy();
    expect(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByText(/Menampilkan 2 dari/).textContent).toBe("Menampilkan 2 dari 3 peserta · Perlu tindakan");
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.click(within(grupChip()).getByRole("button", { name: "Semua 6 peserta" }));
    expect(await screen.findByText("Budi Santoso")).toBeTruthy();
    expect(api).toHaveBeenLastCalledWith(PESANAN);
  });

  test("saringan tanpa hasil: keadaan kosong menjelaskan dan kembali ke semua peserta", async () => {
    const tanpaTindakan = { ...RINGKASAN, needs_action: 0, expired: 0, send_failed: 0, sent: 4 };
    const api = vi.fn((_: string, __?: string, saringan?: SaringanUndangan) =>
      ok({ items: saringan === undefined ? SEMUA : [], hasMore: false, nextCursor: null, ringkasan: tanpaTindakan }),
    );
    render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: api })} />, dalamMain);
    await screen.findByText("Andi Wijaya");
    fireEvent.click(within(grupChip()).getByRole("button", { name: "Perlu tindakan 0 peserta" }));
    expect(await screen.findByRole("heading", { level: 3, name: "Tidak ada yang perlu ditindaklanjuti" })).toBeTruthy();
    expect(screen.queryByText("Belum ada daftar peserta")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan semua peserta" }));
    expect(await screen.findByText("Andi Wijaya")).toBeTruthy();
  });

  test("kirim ulang memperbarui ringkasan tanpa memuat ulang; Muat lebih banyak memakai saringan yang sama", async () => {
    // Halaman pertama dan kedua saringan Perlu tindakan; saringan dicatat lewat argumen panggilan. Seperti server
    // (TD-2762), ringkasan hanya ada di halaman pertama; halaman lanjutan tanpa ringkasan tidak menghapus chip.
    const halaman = vi.fn<KlienPesanan["peserta"]>((_, cursor) =>
      ok({
        items: cursor === undefined ? [ANDI] : [CITRA],
        hasMore: cursor === undefined,
        nextCursor: cursor === undefined ? "k1" : null,
        ...(cursor === undefined ? { ringkasan: RINGKASAN } : {}),
      }),
    );
    const kirim = vi.fn<KlienPesanan["kirimUlangUndangan"]>(() =>
      ok({ status: "queued" as const, invited_at: "2026-12-09T03:00:00Z", expires_at: "2026-12-12T03:00:00Z", resend_available: false }),
    );
    render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: halaman, kirimUlangUndangan: kirim })} />, dalamMain);
    await screen.findByText("Andi Wijaya");
    fireEvent.click(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" }));
    await waitFor(() => {
      expect(halaman).toHaveBeenLastCalledWith(PESANAN, undefined, "needs_action");
    });
    fireEvent.click(await screen.findByRole("button", { name: "Tampilkan lebih banyak" }));
    expect(await screen.findByText("Citra Dewi")).toBeTruthy();
    expect(halaman).toHaveBeenLastCalledWith(PESANAN, "k1", "needs_action");
    expect(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Kirim ulang untuk Andi Wijaya" }));
    expect(await screen.findByText("Undangan sedang dikirim")).toBeTruthy();
    expect(within(grupChip()).getByRole("button", { name: "Perlu tindakan 2 peserta" })).toBeTruthy();
    expect(within(grupChip()).getByRole("button", { name: "Menunggu dikirim 1 peserta" })).toBeTruthy();
    expect(within(grupChip()).getByRole("button", { name: "Gagal kirim 1 peserta" })).toBeTruthy();
  });

  test("negatif: tanpa ringkasan dari server chip tidak tampil; galat akses saat menyaring dialihkan; 404 tanpa data", async () => {
    render(
      <PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: () => ok({ items: SEMUA, hasMore: false, nextCursor: null }) })} />,
      dalamMain,
    );
    await screen.findByText("Andi Wijaya");
    expect(screen.queryByRole("group", { name: "Saring peserta menurut status undangan" })).toBeNull();
    cleanup();

    const arahkan = vi.fn();
    const api = vi.fn((_: string, __?: string, saringan?: SaringanUndangan) =>
      saringan === undefined
        ? ok({ items: SEMUA, hasMore: false, nextCursor: null, ringkasan: RINGKASAN })
        : Promise.resolve({ ok: false as const, status: 401, kode: RC.belumLogin, pesan: "x" }),
    );
    render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: api })} arahkan={arahkan} />, dalamMain);
    await screen.findByText("Andi Wijaya");
    fireEvent.click(within(grupChip()).getByRole("button", { name: "Gagal kirim 2 peserta" }));
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalledWith("/auth/login");
    });
    expect(screen.queryByText("Andi Wijaya")).toBeNull();
    cleanup();

    const api404 = vi.fn((_: string, __?: string, saringan?: SaringanUndangan) =>
      saringan === undefined
        ? ok({ items: SEMUA, hasMore: false, nextCursor: null, ringkasan: RINGKASAN })
        : Promise.resolve({ ok: false as const, status: 404, kode: RC.tidakDitemukan, pesan: "x" }),
    );
    render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: api404 })} />, dalamMain);
    await screen.findByText("Andi Wijaya");
    fireEvent.click(within(grupChip()).getByRole("button", { name: "Perlu tindakan 3 peserta" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeTruthy();
    expect(screen.queryByText("Andi Wijaya")).toBeNull();
    expect(screen.queryByRole("group", { name: "Saring peserta menurut status undangan" })).toBeNull();
  });
});

// trace: KEPUTUSAN-3106, TD-2081 (peserta dihapus/dianonimkan di tab Peserta pesanan)
describe("Tab Peserta: peserta yang tidak lagi terdaftar (KEPUTUSAN-3106)", () => {
  test("negatif: tanpa nama, kontak, nomor induk, keterangan, dan aksi undangan; status undangan tetap", async () => {
    const P4 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d04";
    // Server mengirim null; isi "bocor" di sini memastikan layar juga tidak menampilkan sisa nilai bila registered false.
    const hilang: Peserta = {
      ...peserta(P4, "Rahasia Lama", "send_failed", true),
      full_name: null,
      email_masked: "r***@contoh.co.id",
      phone_masked: "****7788",
      employee_number: "EMP-9",
      registered: false,
    };
    const api = vi.fn(() => ok({ items: [ANDI, hilang], hasMore: false, nextCursor: null, ringkasan: RINGKASAN }));
    const { container } = render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: api })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Peserta pesanan" });
    const baris = within(tabel).getByRole("row", { name: /Peserta tidak lagi terdaftar/ });
    expect(within(baris).queryByRole("button")).toBeNull();
    expect(within(baris).queryByRole("link")).toBeNull();
    expect(baris.textContent).toContain("Gagal kirim");
    expect(baris.textContent).not.toMatch(/Rahasia|r\*\*\*@|7788|EMP-9/);
    const sel = [...baris.querySelectorAll("td.rs-kol-lebar")].map((t) => t.textContent);
    expect(sel).toEqual(["-", "-", "-"]);
    expect([...baris.querySelectorAll(".rs-ringkas-ponsel dd")].map((d) => d.textContent)).toEqual(["-", "-", "-"]);
    // Baris lain tetap lengkap dengan aksinya.
    const andi = within(tabel).getByRole("row", { name: /Andi Wijaya/ });
    expect(within(andi).getByRole("button", { name: /untuk Andi Wijaya/ })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});

// trace: TD-2321, TD-2420 (kursor keyset: peserta yang dihapus di tengah penelusuran muncul lagi tanpa nama di halaman berikutnya)
describe("Tab Peserta: muat lagi tanpa peserta ganda (TD-2321)", () => {
  test("negatif: peserta yang sudah tampil lalu muncul lagi tanpa nama di halaman berikutnya hanya tampil sekali, tanpa aksi", async () => {
    const BUDI = peserta(P2, "Budi Santoso", "send_failed", true);
    // Budi dihapus sesudah halaman pertama: halaman berikutnya memuatnya lagi tanpa nama dan kontak.
    const budiTerhapus: Peserta = { ...BUDI, full_name: null, email_masked: null, phone_masked: null, employee_number: null, registered: false };
    const halaman = vi.fn((_: string, cursor?: string) =>
      ok({
        items: cursor === undefined ? [ANDI, BUDI] : [CITRA, budiTerhapus],
        hasMore: cursor === undefined,
        nextCursor: cursor === undefined ? "k1" : null,
        ringkasan: RINGKASAN,
      }),
    );
    const galatKonsol = vi.spyOn(console, "error").mockImplementation(() => undefined);
    render(<PesertaPesanan csrfToken="c" id={PESANAN} klien={pesanan({ peserta: halaman })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Peserta pesanan" });
    expect(within(tabel).getByRole("button", { name: "Kirim ulang untuk Budi Santoso" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan lebih banyak" }));
    await waitFor(() => {
      expect(within(tabel).getByText("Citra Dewi")).toBeTruthy();
    });
    expect(halaman).toHaveBeenLastCalledWith(PESANAN, "k1");
    expect(within(tabel).queryByText("Budi Santoso")).toBeNull();
    expect(within(tabel).queryByRole("button", { name: /untuk Budi Santoso/ })).toBeNull();
    expect(within(tabel).getAllByText("Peserta tidak lagi terdaftar")).toHaveLength(1);
    const namaBaris = within(tabel)
      .getAllByRole("rowheader")
      .map((r) => r.firstElementChild?.textContent);
    expect(namaBaris).toEqual(["Andi Wijaya", "Citra Dewi", "Peserta tidak lagi terdaftar"]);
    const hilang = within(tabel).getByRole("row", { name: /Peserta tidak lagi terdaftar/ });
    expect(within(hilang).queryByRole("button")).toBeNull();
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 3 dari 6 peserta");
    expect(screen.queryByRole("button", { name: "Tampilkan lebih banyak" })).toBeNull();
    // Tanpa peringatan kunci React ganda.
    expect(galatKonsol.mock.calls.flat().join(" ")).not.toMatch(/same key/);
    galatKonsol.mockRestore();
  });
});
