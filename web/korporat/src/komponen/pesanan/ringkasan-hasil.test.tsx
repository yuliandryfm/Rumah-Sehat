import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import type React from "react";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import {
  buatKlienPesanan,
  type BerkasKehadiran,
  type DaftarRingkasanHasil,
  type DetailRingkasanHasil,
  type DetailPesanan,
  type KlienPesanan,
} from "../../lib/pesanan/klien.ts";
import {
  TEKS_PESERTA_TIDAK_TERDAFTAR,
  TEKS_RINGKASAN_TIDAK_TERSEDIA,
  adaRingkasanHasil,
  labelKesimpulanHasil,
  ruteDetailRingkasanHasil,
  ruteRingkasanHasilPesanan,
} from "../../lib/pesanan/model.ts";
import { DetailRingkasanHasilPeserta } from "./DetailRingkasanHasilPeserta.tsx";
import { RingkasanHasilPesanan } from "./RingkasanHasilPesanan.tsx";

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
const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const P1 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c01";
const P2 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c02";
const P3 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c03";
const P4 = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1c04";

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));
const klien = (o: Partial<KlienPesanan>): KlienPesanan => ({
  daftar: tidakDipakai,
  detail: tidakDipakai,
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

const detail = (status: DetailPesanan["status"]): DetailPesanan => ({
  corporate_order_id: ID,
  created_at: "2026-12-01T03:00:00Z",
  status,
  service_name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  partner_name: "Klinik Sehat Sentosa",
  location_kind: "partner_site",
  participant_count: 25,
  catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  onsite_address: null,
  status_history: [{ status: "awaiting_payment", changed_at: "2026-12-01T03:00:00Z" }],
  schedule_changes: [],
});
const terjadwal = detail("scheduled");

const daftar = (o: Partial<DaftarRingkasanHasil> = {}): DaftarRingkasanHasil => ({
  items: [
    { participant_id: P1, full_name: "Andi Wijaya", employee_number: "KRY-001", conclusion: "fit_with_notes", registered: true },
    { participant_id: P2, full_name: "Budi Santoso", employee_number: null, conclusion: null, registered: true },
    { participant_id: P3, full_name: "Citra Dewi", employee_number: "KRY-003", conclusion: null, registered: true },
  ],
  next_cursor: null,
  has_more: false,
  ...o,
});

describe("RingkasanHasilPesanan (US-1914)", () => {
  test("model: label kesimpulan KEPUTUSAN-1789; nilai kosong atau tak dikenal = teks seragam, tidak ditebak; rute ter-encode", () => {
    expect(["fit", "fit_with_notes", "temporarily_unfit"].map(labelKesimpulanHasil)).toEqual(["Fit", "Fit dengan catatan", "Tidak fit sementara"]);
    for (const asing of [null, "", "unfit", "toString", "diabetes"]) {
      expect(labelKesimpulanHasil(asing)).toBe(TEKS_RINGKASAN_TIDAK_TERSEDIA);
    }
    expect(TEKS_RINGKASAN_TIDAK_TERSEDIA).toBe("Ringkasan tidak tersedia");
    expect(ruteRingkasanHasilPesanan("../x")).toBe("/pesanan/..%2Fx/ringkasan-hasil");
    expect(adaRingkasanHasil("scheduled") && adaRingkasanHasil("completed")).toBe(true);
    expect(["awaiting_payment", "paid_awaiting_schedule", "cancelled"].some(adaRingkasanHasil)).toBe(false);
  });

  // trace: US-1914 AC1, AC2, AC3, AC7; brief KR-39 (teks netral, tanpa warna atau ikon penilaian, tanpa agregat)
  test("kesimpulan hanya untuk yang menyetujui; lainnya teks seragam; tanpa hasil lengkap, jumlah, atau kontrol persetujuan", async () => {
    const { container } = render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => ok(daftar()) })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(within(tabel).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Nama", "Nomor induk karyawan", "Ringkasan"]);
    const andi = within(tabel).getByRole("row", { name: /Andi Wijaya/ });
    expect(andi.textContent).toContain("Fit dengan catatan");
    expect(andi.textContent).toContain("Dibagikan atas persetujuan peserta");
    // Dua peserta tanpa kesimpulan tampil identik (HR tidak dapat membedakan sebabnya).
    const sel = (nama: RegExp) => [...within(tabel).getByRole("row", { name: nama }).querySelectorAll("td")].at(-1)?.textContent;
    expect(sel(/Budi Santoso/)).toBe("Ringkasan tidak tersedia");
    expect(sel(/Citra Dewi/)).toBe("Ringkasan tidak tersedia");
    expect(screen.getByRole("link", { name: "Ringkasan hasil" }).getAttribute("aria-current")).toBe("page");
    // Netral: tanpa badge warna, ikon, atau kelas nada pada sel ringkasan.
    expect(tabel.querySelector(".rs-badge, svg, [class*='success'], [class*='danger'], [class*='warning']")).toBeNull();
    // AC3, AC7: tanpa hasil lengkap, unduh PDF, statistik, atau kontrol persetujuan.
    expect(container.textContent).not.toMatch(/PDF|diagnosis|persen|%|nilai lab|tindak lanjut/i);
    expect(screen.queryByRole("list", { name: /jumlah/i })).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByRole("button", { name: /setuju|tarik|beri/i })).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  // trace: US-1914 AC5 (ekspor), brief KR-38/KR-39 (kalimat penarikan di dialog ekspor)
  test("unduh CSV lewat dialog yang menyatakan unduhan lama tidak terhapus bila persetujuan ditarik", async () => {
    const simpan = vi.fn<(b: BerkasKehadiran) => void>();
    const unduhRingkasanHasil = vi.fn(() => ok({ isi: new Blob(["a"]), namaBerkas: "ringkasan-1a2b3c4d.csv" }));
    render(
      <RingkasanHasilPesanan csrfToken="c" id={ID} simpan={simpan} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => ok(daftar()), unduhRingkasanHasil })} />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Unduh CSV" }));
    const dialog = await screen.findByRole("dialog", { name: "Unduh ringkasan hasil?" });
    expect(within(dialog).getByText("Ringkasan yang sudah Anda unduh tidak ikut terhapus bila peserta menarik persetujuan.")).toBeTruthy();
    expect(unduhRingkasanHasil).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(unduhRingkasanHasil).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Unduh CSV" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Unduh CSV" }));
    await waitFor(() => {
      expect(simpan).toHaveBeenCalledTimes(1);
    });
    expect(simpan.mock.calls[0]?.[0]?.namaBerkas).toBe("ringkasan-1a2b3c4d.csv");
    expect(unduhRingkasanHasil).toHaveBeenCalledWith(ID);
  });

  test("galat unduh tampil tanpa berkas dan dialog tertutup", async () => {
    const simpan = vi.fn();
    render(
      <RingkasanHasilPesanan
        csrfToken="c"
        id={ID}
        simpan={simpan}
        klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => ok(daftar()), unduhRingkasanHasil: () => Promise.resolve(galat(503, null)) })}
      />,
      dalamMain,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Unduh CSV" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Unduh CSV" }));
    expect(await screen.findByText("Berkas tidak dapat diunduh")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(simpan).not.toHaveBeenCalled();
  });

  test("pesanan belum Terjadwal: penjelasan tanpa memanggil ringkasan; 409 3292 dari server diperlakukan sama", async () => {
    const ringkasanHasil = vi.fn(() => ok(daftar()));
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(detail("awaiting_payment")), ringkasanHasil })} />, dalamMain);
    expect(await screen.findByText("Ringkasan hasil belum tersedia")).toBeTruthy();
    expect(ringkasanHasil).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Unduh CSV" })).toBeNull();
    cleanup();
    render(
      <RingkasanHasilPesanan
        csrfToken="c"
        id={ID}
        klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => Promise.resolve(galat(409, amplopGalat(RC.ringkasanHasilBelumTersedia))) })}
      />,
      dalamMain,
    );
    expect(await screen.findByText("Ringkasan hasil belum tersedia")).toBeTruthy();
  });

  // trace: US-1914 AC8 (persetujuan ditarik: memuat ulang tidak menampilkan lagi)
  test("setiap pemasangan bertanya ke server; kesimpulan yang sudah ditarik tidak muncul lagi", async () => {
    const ringkasanHasil = vi
      .fn<KlienPesanan["ringkasanHasil"]>()
      .mockImplementationOnce(() => ok(daftar()))
      .mockImplementationOnce(() => ok(daftar({ items: daftar().items.map((i) => ({ ...i, conclusion: null })) })));
    const api = klien({ detail: () => ok(terjadwal), ringkasanHasil });
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={api} />, dalamMain);
    expect(await screen.findByText("Fit dengan catatan")).toBeTruthy();
    cleanup();
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={api} />, dalamMain);
    await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(screen.queryByText("Fit dengan catatan")).toBeNull();
    expect(screen.getAllByText("Ringkasan tidak tersedia")).toHaveLength(3);
    expect(ringkasanHasil).toHaveBeenCalledTimes(2);
  });

  test("halaman berikutnya ditambahkan ke daftar; jumlah peserta yang dimuat bukan statistik hasil", async () => {
    const ringkasanHasil = vi.fn((_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? daftar({ items: daftar().items.slice(0, 2), next_cursor: "k1", has_more: true })
          : daftar({ items: daftar().items.slice(2), next_cursor: null, has_more: false }),
      ),
    );
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil })} />, dalamMain);
    fireEvent.click(await screen.findByRole("button", { name: "Tampilkan lebih banyak" }));
    expect(await screen.findByText("Citra Dewi")).toBeTruthy();
    expect(ringkasanHasil).toHaveBeenLastCalledWith(ID, "k1");
    expect(screen.queryByRole("button", { name: "Tampilkan lebih banyak" })).toBeNull();
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 3 peserta");
  });

  // trace: TD-2321 (kursor keyset: peserta yang dihapus di tengah penelusuran muncul lagi di bagian tidak lagi terdaftar)
  test("negatif: peserta yang sudah tampil lalu muncul lagi tanpa nama di halaman berikutnya hanya tampil sekali", async () => {
    const [andi, budi, citra] = daftar().items;
    if (andi === undefined || budi === undefined || citra === undefined) throw new Error("data uji");
    const ringkasanHasil = vi.fn((_: string, kursor?: string) =>
      ok(
        kursor === undefined
          ? daftar({ items: [andi, budi], next_cursor: "k1", has_more: true })
          : daftar({
              items: [citra, { participant_id: P2, full_name: null, employee_number: null, conclusion: null, registered: false }],
              next_cursor: null,
              has_more: false,
            }),
      ),
    );
    const galatKonsol = vi.spyOn(console, "error").mockImplementation(() => undefined);
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil })} />, dalamMain);
    expect(await screen.findByText("Budi Santoso")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan lebih banyak" }));
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    await waitFor(() => {
      expect(within(tabel).getAllByText(TEKS_PESERTA_TIDAK_TERDAFTAR)).toHaveLength(1);
    });
    expect(screen.queryByText("Budi Santoso")).toBeNull();
    // Sel pertama memuat ringkasan ponsel ("Nomor induk ...") setelah nama; yang dibandingkan hanya namanya.
    const namaBaris = within(tabel)
      .getAllByRole("row")
      .slice(1)
      .map((r) => r.querySelector("th, td")?.textContent.replace(/Nomor induk.*$/, ""));
    expect(namaBaris).toEqual([
      "Andi Wijaya",
      "Citra Dewi",
      TEKS_PESERTA_TIDAK_TERDAFTAR,
    ]);
    expect(screen.getByText(/Menampilkan/).textContent).toBe("Menampilkan 3 peserta");
    // Tanpa peringatan kunci React ganda.
    expect(galatKonsol.mock.calls.flat().join(" ")).not.toMatch(/same key/);
    galatKonsol.mockRestore();
  });

  // trace: US-1914 (isolasi tenant: pesanan perusahaan lain = tidak ditemukan)
  // trace: KEPUTUSAN-3106, TD-1908 (peserta dihapus/dianonimkan: tanpa nama, nomor induk, dan tautan detail)
  test("negatif: peserta yang tidak lagi terdaftar tampil tanpa nama, nomor induk, atau tautan detail", async () => {
    const d = daftar();
    const isi = {
      ...d,
      items: [...d.items, { participant_id: P4, full_name: null, employee_number: null, conclusion: null, registered: false }],
    };
    const { container } = render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => ok(isi) })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(TEKS_PESERTA_TIDAK_TERDAFTAR).toBe("Peserta tidak lagi terdaftar");
    const baris = within(tabel).getByRole("row", { name: /Peserta tidak lagi terdaftar/ });
    expect(within(baris).queryByRole("link")).toBeNull();
    const sel = [...baris.querySelectorAll("td")].map((t) => t.textContent);
    expect(sel).toEqual(["-", TEKS_RINGKASAN_TIDAK_TERSEDIA]);
    expect(baris.querySelector(".rs-ringkas-ponsel dd")?.textContent).toBe("-");
    // Hanya satu baris pengganti; peserta lain tetap bernama dan Andi tetap bertaut.
    expect(within(tabel).getAllByText(TEKS_PESERTA_TIDAK_TERDAFTAR)).toHaveLength(1);
    expect(within(tabel).getByRole("link", { name: "Andi Wijaya" })).toBeTruthy();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("negatif: pesanan perusahaan lain tampil sebagai data tidak ditemukan", async () => {
    render(
      <RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => Promise.resolve(galat(404, amplopGalat(RC.tidakDitemukan))) })} />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { name: "Data tidak ditemukan" })).toBeTruthy();
  });

  test("klien: daftar dan CSV lewat BFF dengan CSRF; jenis berkas selain CSV dan nama berkas tak aman ditolak", async () => {
    const dipanggil: string[] = [];
    let ekspor = { file_name: "ringkasan-1a2b3c4d.csv", content_type: "text/csv; charset=utf-8", content: "Nama\r\n" };
    const f = vi.fn((r: Request) => {
      const u = new URL(r.url);
      dipanggil.push(`${r.method} ${u.pathname}${u.search} csrf=${r.headers.get("x-csrf-token") ?? ""}`);
      return json(200, amplop(u.pathname.endsWith("result-summary-export") ? ekspor : daftar()));
    });
    const k = buatKlienPesanan("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const r = await k.ringkasanHasil(ID, "k1");
    expect(r.ok && r.data.items.length).toBe(3);
    const b = await k.unduhRingkasanHasil(ID);
    expect(b.ok && b.data.namaBerkas).toBe("ringkasan-1a2b3c4d.csv");
    expect(b.ok && (await b.data.isi.text())).toBe("Nama\r\n");
    expect(dipanggil).toEqual([
      `GET /bff/v1/corporate/orders/${ID}/result-summaries?limit=50&cursor=k1 csrf=c`,
      `GET /bff/v1/corporate/orders/${ID}/result-summary-export csrf=c`,
    ]);
    ekspor = { ...ekspor, file_name: "../x.csv" };
    const n = await k.unduhRingkasanHasil(ID);
    expect(n.ok && n.data.namaBerkas).toBe("ringkasan-hasil.csv");
    ekspor = { ...ekspor, content_type: "text/html" };
    expect(await k.unduhRingkasanHasil(ID)).toMatchObject({ ok: false, status: 502 });
  });
});

describe("DetailRingkasanHasilPeserta (US-1914 AC2, TD-1527)", () => {
  const rinci = (o: Partial<DetailRingkasanHasil> = {}): DetailRingkasanHasil => ({
    participant_id: P1,
    full_name: "Andi Wijaya",
    employee_number: "KRY-001",
    conclusion: "fit_with_notes",
    registered: true,
    ...o,
  });

  test("rute detail ter-encode; daftar menautkan hanya peserta yang kesimpulannya terbuka", async () => {
    expect(ruteDetailRingkasanHasil("../x", "a/b")).toBe("/pesanan/..%2Fx/ringkasan-hasil/a%2Fb");
    render(<RingkasanHasilPesanan csrfToken="c" id={ID} klien={klien({ detail: () => ok(terjadwal), ringkasanHasil: () => ok(daftar()) })} />, dalamMain);
    const tabel = await screen.findByRole("table", { name: "Ringkasan hasil peserta" });
    expect(within(tabel).getByRole("link", { name: "Andi Wijaya" }).getAttribute("href")).toBe(`/pesanan/${ID}/ringkasan-hasil/${P1}`);
    // Peserta tanpa kesimpulan tidak ditautkan: tidak ada percobaan buka yang pasti ditolak.
    expect(within(tabel).queryByRole("link", { name: "Budi Santoso" })).toBeNull();
    expect(within(tabel).queryByRole("link", { name: "Citra Dewi" })).toBeNull();
  });

  // trace: brief KR-39 (teks netral tanpa warna/ikon penilaian), US-1914 AC3, AC7
  test("kesimpulan tampil sebagai teks netral tanpa badge, ikon, warna penilaian, atau hasil lengkap", async () => {
    const ringkasanHasilPeserta = vi.fn(() => ok(rinci()));
    const { container } = render(<DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P1} klien={klien({ ringkasanHasilPeserta })} />, dalamMain);
    expect(await screen.findByRole("heading", { level: 1, name: "Andi Wijaya" })).toBeTruthy();
    expect(ringkasanHasilPeserta).toHaveBeenCalledWith(ID, P1);
    expect(screen.getByText("Fit dengan catatan")).toBeTruthy();
    expect(screen.getByText("Dibagikan atas persetujuan peserta")).toBeTruthy();
    expect(screen.getByText("KRY-001")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Ringkasan hasil" }).getAttribute("aria-current")).toBe("page");
    expect(screen.getByRole("link", { name: "Kembali ke ringkasan hasil" }).getAttribute("href")).toBe(`/pesanan/${ID}/ringkasan-hasil`);
    expect(container.querySelector(".rs-badge, svg, [class*='success'], [class*='danger'], [class*='warning']")).toBeNull();
    expect(container.textContent).not.toMatch(/PDF|diagnosis|persen|%|nilai lab|tindak lanjut/i);
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test.each([
    ["tanpa persetujuan, ditarik, atau belum ada ringkasan", null as DetailRingkasanHasil["conclusion"]],
    ["nilai tak dikenal dari server", "diabetes" as DetailRingkasanHasil["conclusion"]],
  ])("jawaban seragam untuk %s: Ringkasan tidak tersedia, tanpa petunjuk sebab", async (_n, conclusion) => {
    const { container } = render(
      <DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P2} klien={klien({ ringkasanHasilPeserta: () => ok(rinci({ participant_id: P2, full_name: "Budi Santoso", employee_number: null, conclusion })) })} />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { level: 1, name: "Budi Santoso" })).toBeTruthy();
    expect(screen.getAllByText("Ringkasan tidak tersedia").length).toBeGreaterThan(0);
    expect(screen.queryByText("Dibagikan atas persetujuan peserta")).toBeNull();
    expect(screen.queryByText(/Fit|Tidak fit/)).toBeNull();
    expect(container.textContent).not.toMatch(/menarik persetujuan:|ditarik oleh|belum menyetujui:/i);
  });

  // trace: KEPUTUSAN-3106, TD-1908 (URL detail lama peserta yang dihapus/dianonimkan)
  test("negatif: detail peserta yang tidak lagi terdaftar tanpa nama dan nomor induk, dengan jalan kembali", async () => {
    const { container } = render(
      <DetailRingkasanHasilPeserta
        csrfToken="c"
        id={ID}
        pesertaId={P4}
        klien={klien({ ringkasanHasilPeserta: () => ok(rinci({ participant_id: P4, full_name: null, employee_number: null, conclusion: null, registered: false })) })}
      />,
      dalamMain,
    );
    expect(await screen.findByRole("heading", { level: 1, name: "Peserta tidak lagi terdaftar" })).toBeTruthy();
    expect(screen.getByText(TEKS_RINGKASAN_TIDAK_TERSEDIA)).toBeTruthy();
    expect(screen.queryByText("Nomor induk karyawan")).toBeNull();
    expect(screen.queryByText("Dibagikan atas persetujuan peserta")).toBeNull();
    expect(screen.getByRole("link", { name: "Kembali ke ringkasan hasil" }).getAttribute("href")).toBe(`/pesanan/${ID}/ringkasan-hasil`);
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("404 = Data tidak ditemukan; 409 belum terjadwal = belum tersedia; sesi berakhir diarahkan; galat lain pesan umum", async () => {
    const { unmount } = render(<DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P3} klien={klien({ ringkasanHasilPeserta: () => Promise.resolve(galat(404, null)) })} />, dalamMain);
    expect(await screen.findByText("Data tidak ditemukan")).toBeTruthy();
    unmount();
    const b = render(
      <DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P1} klien={klien({ ringkasanHasilPeserta: () => Promise.resolve(galat(409, amplopGalat(RC.ringkasanHasilBelumTersedia))) })} />,
      dalamMain,
    );
    expect(await screen.findByText("Ringkasan hasil belum tersedia")).toBeTruthy();
    b.unmount();
    const arahkan = vi.fn();
    const c = render(
      <DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P1} arahkan={arahkan} klien={klien({ ringkasanHasilPeserta: () => Promise.resolve(galat(401, null)) })} />,
      dalamMain,
    );
    await waitFor(() => {
      expect(arahkan).toHaveBeenCalled();
    });
    c.unmount();
    render(<DetailRingkasanHasilPeserta csrfToken="c" id={ID} pesertaId={P1} klien={klien({ ringkasanHasilPeserta: () => Promise.resolve(galat(503, null)) })} />, dalamMain);
    expect(await screen.findByText("Ringkasan hasil tidak dapat dimuat")).toBeTruthy();
  });
});
