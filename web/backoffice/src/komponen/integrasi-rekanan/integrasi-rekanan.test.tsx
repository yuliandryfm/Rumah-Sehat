import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import {
  buatKlienIntegrasi,
  galatIntegrasi,
  type DetailIntegrasi,
  type Gagal,
  type Hasil,
  type KlienIntegrasi,
  type Pemantauan,
  type RingkasanIntegrasi,
} from "../../lib/integrasi-rekanan/klien.ts";
import { badgeIntegrasi, galatAlasan, labelArah, labelPesan, lamaSejak, waktuWib } from "../../lib/integrasi-rekanan/model.ts";
import { DaftarIntegrasiRekanan } from "./DaftarIntegrasiRekanan.tsx";
import { DetailIntegrasiRekanan } from "./DetailIntegrasiRekanan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

vi.mock("next/navigation", () => ({ usePathname: () => "/integrasi-rekanan", useRouter: () => ({ push: vi.fn(), refresh: vi.fn() }) }));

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

const A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d01";
const B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1d02";
const KINI = "2027-03-01T03:00:00Z";

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true, data });
const gagal = (status: number, kode: string | null, isian: Gagal["isian"] = []): Promise<Gagal> =>
  Promise.resolve({ ok: false, status, kode, pesan: galatIntegrasi(status, kode === null ? null : amplopGalat(kode)).pesan, isian });

const ringkas = (o: Partial<RingkasanIntegrasi> = {}): RingkasanIntegrasi => ({
  partner_id: A,
  display_name: "Klinik Sehat Sentosa",
  legal_name: "PT Klinik Sehat Sentosa",
  partner_type: "clinic",
  city_name: "Makassar",
  system_source: "own_system",
  lifecycle_status: "active",
  integration_status: "active",
  status_changed_at: "2027-02-01T03:00:00Z",
  last_success_at: "2027-03-01T02:55:00Z",
  last_failure_at: null,
  failing_since: null,
  error_count_24h: 0,
  ...o,
});

const pantau = (partners: RingkasanIntegrasi[]): Pemantauan => ({
  as_of: KINI,
  disrupted_after_minutes: 30,
  integrated: { clinics: 4, labs: 2 },
  partners,
});

const detail = (o: Partial<DetailIntegrasi> = {}, p: Partial<RingkasanIntegrasi> = {}): DetailIntegrasi => {
  const partner = ringkas({ integration_status: "testing", ...p });
  return {
    as_of: KINI,
    disrupted_after_minutes: 30,
    partner,
    status_reason: null,
    allowed_statuses: (["testing", "active", "inactive"] as const).filter((s) => s !== partner.integration_status),
    recent_errors: [],
    ...o,
  };
};

function klienPalsu(o: Partial<KlienIntegrasi> = {}): KlienIntegrasi {
  return {
    daftar: vi.fn(() => ok(pantau([]))),
    detail: vi.fn(() => ok(detail())),
    ubahStatus: vi.fn(() => ok(detail({}, { integration_status: "active" }))),
    ...o,
  };
}

describe("model pemantauan integrasi", () => {
  // trace: US-1405 AC1 (badge bertulisan lima status, D-C09; DG §5.6 status tidak hanya warna)
  test("badge lima status bertulisan; Terganggu berbahaya; nilai asing netral apa adanya", () => {
    expect(badgeIntegrasi("active")).toEqual({ label: "Aktif", tone: "success" });
    expect(badgeIntegrasi("disrupted")).toEqual({ label: "Terganggu", tone: "danger" });
    expect(badgeIntegrasi("testing").label).toBe("Uji coba");
    expect(badgeIntegrasi("not_started").label).toBe("Belum dimulai");
    expect(badgeIntegrasi("inactive")).toEqual({ label: "Nonaktif", tone: "neutral" });
    expect(badgeIntegrasi("lain")).toEqual({ label: "lain", tone: "neutral" });
    expect(labelArah("outbound_webhook")).toBe("Kirim ke rekanan");
    expect(labelPesan("slot_changes")).toBe("Perubahan slot");
    expect(labelPesan("lab_result")).toBe("Hasil lab");
    expect(labelPesan("x_baru")).toBe("x_baru");
  });

  test("waktu WIB, lama sejak, dan validasi alasan sama dengan server (1-500 code point)", () => {
    expect(waktuWib(null)).toBe("Belum pernah");
    expect(waktuWib("2027-03-01T03:00:00Z")).toMatch(/10[.:]00 WIB$/);
    expect(lamaSejak("2027-03-01T01:55:00Z", KINI)).toBe("1 j 05 m");
    expect(lamaSejak("2027-02-26T03:00:00Z", KINI)).toBe("3 hari");
    expect(lamaSejak("2027-03-01T02:29:00Z", KINI)).toBe("31 m");
    expect(lamaSejak(null, KINI)).toBeNull();
    expect(galatAlasan("   ")).toMatch(/Tulis alasan/);
    expect(galatAlasan("x".repeat(500))).toBeNull();
    expect(galatAlasan("x".repeat(501))).toMatch(/500/);
    expect(galatAlasan("😀".repeat(500))).toBeNull();
  });
});

describe("klien pemantauan integrasi", () => {
  test("memanggil BFF dengan CSRF; ubah status mengirim status, status dilihat, dan alasan; 3005 berpesan sendiri", async () => {
    const panggilan: [string, string, string | null, unknown][] = [];
    const f = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const r = input instanceof Request ? input : new Request(input, init);
      const u = new URL(r.url);
      panggilan.push([r.method, u.pathname, r.headers.get("x-csrf-token"), r.method === "PUT" ? await r.json() : null]);
      if (r.method === "PUT") return Response.json(amplopGalat(RC.konflikStatus), { status: 409 });
      if (u.pathname.endsWith(A)) return Response.json(amplop(detail()), { status: 200 });
      return Response.json(amplop(pantau([ringkas()])), { status: 200 });
    });
    const k = buatKlienIntegrasi("csrf-uji", { basis: "http://bff.test/bff", fetch: f });
    const d = await k.daftar();
    expect(d.ok && d.data.partners.length).toBe(1);
    expect((await k.detail(A)).ok).toBe(true);
    const h = await k.ubahStatus(A, "active", "testing", "Lulus uji");
    expect(h.ok).toBe(false);
    if (!h.ok) {
      expect(h.kode).toBe(RC.konflikStatus);
      expect(h.pesan).toMatch(/sudah berubah/);
    }
    expect(panggilan).toEqual([
      ["GET", "/bff/backoffice/v1/partner-integrations", "csrf-uji", null],
      ["GET", `/bff/backoffice/v1/partner-integrations/${A}`, "csrf-uji", null],
      ["PUT", `/bff/backoffice/v1/partner-integrations/${A}/status`, "csrf-uji", { status: "active", expected_status: "testing", reason: "Lulus uji" }],
    ]);
    expect(galatIntegrasi(403, null).pesan).toMatch(/Super Admin dan Verifikator/);
  });
});

describe("DaftarIntegrasiRekanan", () => {
  // trace: US-1405 AC1-AC3, D-C09 (Terganggu ditandai di atas tabel)
  test("tabel status, sinkron terakhir, galat 24 jam, KPI; peringatan Terganggu di atas tabel; saring status", async () => {
    const klien = klienPalsu({
      daftar: vi.fn(() =>
        ok(
          pantau([
            ringkas(),
            ringkas({
              partner_id: B,
              display_name: "Lab Prima Sintetis",
              partner_type: "lab",
              integration_status: "disrupted",
              last_success_at: null,
              failing_since: "2027-03-01T02:00:00Z",
              error_count_24h: 17,
            }),
          ]),
        ),
      ),
    });
    const { container } = render(<DaftarIntegrasiRekanan csrfToken="t" klien={klien} />);
    const tabel = await screen.findByRole("table", { name: "Pemantauan integrasi rekanan" });
    const peringatan = screen.getByText("1 rekanan berstatus Terganggu").closest("[role=status]");
    if (peringatan === null) throw new Error("peringatan Terganggu tidak ada");
    expect(peringatan.textContent).toMatch(/1 rekanan berstatus Terganggu/);
    expect(peringatan.textContent).toMatch(/Lab Prima Sintetis/);
    // Peringatan berada sebelum tabel (D-C09).
    expect(peringatan.compareDocumentPosition(tabel) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const baris = within(tabel).getAllByRole("row");
    expect(baris).toHaveLength(3);
    const lab = within(tabel).getByRole("rowheader", { name: /Lab Prima Sintetis/ }).closest("tr");
    expect(lab?.textContent).toMatch(/Terganggu/);
    expect(lab?.textContent).toMatch(/Gagal terus 1 j 00 m/);
    expect(lab?.textContent).toMatch(/Belum pernah/);
    expect(lab?.textContent).toMatch(/17/);
    expect(screen.getByText("Klinik terintegrasi").parentElement?.textContent).toMatch(/4/);
    expect(screen.getByText("Lab terintegrasi").parentElement?.textContent).toMatch(/2/);
    expect(screen.getByRole("link", { name: "Buka integrasi Lab Prima Sintetis" }).getAttribute("href")).toBe(`/integrasi-rekanan/${B}`);

    fireEvent.change(screen.getByLabelText("Status integrasi"), { target: { value: "active" } });
    expect(within(tabel).getAllByRole("row")).toHaveLength(2);
    expect(within(tabel).queryByText("Lab Prima Sintetis")).toBeNull();
    expect(await pelanggaranA11y(container)).toEqual([]);
  });

  test("tanpa Terganggu tidak ada peringatan; galat 403 ditampilkan dengan pesan sub-peran", async () => {
    render(<DaftarIntegrasiRekanan csrfToken="t" klien={klienPalsu({ daftar: vi.fn(() => ok(pantau([ringkas()]))) })} />);
    await screen.findByRole("table");
    expect(screen.queryByText(/berstatus Terganggu/)).toBeNull();
    cleanup();
    render(<DaftarIntegrasiRekanan csrfToken="t" klien={klienPalsu({ daftar: vi.fn(() => gagal(403, RC.tidakDiizinkan)) })} />);
    expect((await screen.findByRole("alert")).textContent).toMatch(/Super Admin dan Verifikator/);
  });
});

describe("DetailIntegrasiRekanan", () => {
  // trace: US-1405 AC1 (detail + ubah status dengan alasan), US-1401 AC2
  test("menampilkan kesehatan dan galat terbaru; ubah status wajib pilihan dan alasan; berhasil memuat detail baru", async () => {
    const ubah = vi.fn(() =>
      ok(detail({ status_reason: "Semua skenario lulus" }, { integration_status: "active", status_changed_at: "2027-03-01T03:00:00Z" })),
    );
    const klien = klienPalsu({
      detail: vi.fn(() =>
        ok(
          detail(
            {
              recent_errors: [{ occurred_at: "2027-03-01T02:30:00Z", direction: "inbound", message_type: "slot_changes", error_code: "1001", http_status: 422 }],
            },
            { error_count_24h: 1, last_failure_at: "2027-03-01T02:30:00Z" },
          ),
        ),
      ),
      ubahStatus: ubah,
    });
    const { container } = render(<DetailIntegrasiRekanan csrfToken="t" partnerId={A} klien={klien} />);
    const galat = await screen.findByRole("table", { name: "Galat integrasi terbaru" });
    expect(galat.textContent).toMatch(/Masuk dari rekanan/);
    expect(galat.textContent).toMatch(/Perubahan slot/);
    expect(galat.textContent).toMatch(/1001/);
    // Terganggu tidak pernah dapat dipilih; status sekarang (Uji coba) juga tidak.
    const grup = screen.getByRole("group", { name: "Status baru" });
    expect(within(grup).getAllByRole("radio").map((r) => r.getAttribute("value"))).toEqual(["active", "inactive"]);
    expect(await pelanggaranA11y(container)).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "Simpan status" }));
    expect(await screen.findByText("Pilih status baru.")).toBeTruthy();
    expect(screen.getByText("Tulis alasan perubahan status.")).toBeTruthy();
    expect(ubah).not.toHaveBeenCalled();

    fireEvent.click(within(grup).getByRole("radio", { name: "Aktif" }));
    fireEvent.change(screen.getByLabelText("Alasan (wajib)"), { target: { value: "  Semua skenario lulus  " } });
    // Galat isian hilang begitu isian diubah.
    expect(screen.queryByText("Pilih status baru.")).toBeNull();
    expect(screen.queryByText("Tulis alasan perubahan status.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Simpan status" }));
    await waitFor(() => {
      expect(ubah).toHaveBeenCalledWith(A, "active", "testing", "Semua skenario lulus");
    });
    expect((await screen.findByText(/Status integrasi menjadi Aktif/)).textContent).toBeTruthy();
    expect(screen.getByText("Semua skenario lulus")).toBeTruthy();
  });

  test("409 3005: peringatan status berubah dan detail dimuat ulang; 422 alasan ditampilkan di isian", async () => {
    const muat = vi
      .fn<KlienIntegrasi["detail"]>()
      .mockImplementationOnce(() => ok(detail()))
      .mockImplementation(() => ok(detail({}, { integration_status: "inactive", status_changed_at: KINI })));
    const ubah = vi
      .fn<KlienIntegrasi["ubahStatus"]>()
      .mockImplementationOnce(() => gagal(422, RC.dataTidakValid, [{ field: "reason", message: "Alasan memuat karakter yang tidak diizinkan" }]))
      .mockImplementation(() => gagal(409, RC.konflikStatus));
    render(<DetailIntegrasiRekanan csrfToken="t" partnerId={A} klien={klienPalsu({ detail: muat, ubahStatus: ubah })} />);
    const grup = await screen.findByRole("group", { name: "Status baru" });
    fireEvent.click(within(grup).getByRole("radio", { name: "Aktif" }));
    fireEvent.change(screen.getByLabelText("Alasan (wajib)"), { target: { value: "Lulus" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan status" }));
    expect(await screen.findByText("Alasan memuat karakter yang tidak diizinkan")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Simpan status" }));
    expect(await screen.findByText("Status sudah berubah")).toBeTruthy();
    await waitFor(() => {
      expect(muat).toHaveBeenCalledTimes(2);
    });
    expect((await screen.findAllByText("Nonaktif")).length).toBeGreaterThan(0);
  });

  test("Terganggu: peringatan dengan arahan; galat muat 404 ditampilkan", async () => {
    render(
      <DetailIntegrasiRekanan
        csrfToken="t"
        partnerId={A}
        klien={klienPalsu({ detail: vi.fn(() => ok(detail({}, { integration_status: "disrupted", failing_since: "2027-03-01T02:00:00Z" }))) })}
      />,
    );
    expect((await screen.findByText("Integrasi terganggu")).closest("[role=status]")?.textContent).toMatch(/kembali Aktif otomatis/);
    cleanup();
    render(<DetailIntegrasiRekanan csrfToken="t" partnerId={A} klien={klienPalsu({ detail: vi.fn(() => gagal(404, RC.tidakDitemukan)) })} />);
    expect((await screen.findByRole("alert")).textContent).toMatch(/Rekanan tidak ditemukan/);
  });
});

// trace: TD-1501 (tabel pemantauan integrasi di ponsel 390 px, pola tabel ringkas KEPUTUSAN-2220)
describe("tabel pemantauan integrasi di ponsel", () => {
  test("Rekanan, Status integrasi, dan Aksi tetap; sinkron terakhir dan galat 24 jam berlabel di bawah nama rekanan", async () => {
    render(<DaftarIntegrasiRekanan csrfToken="t" klien={klienPalsu({ daftar: vi.fn(() => ok(pantau([ringkas({ error_count_24h: 3 })]))) })} />);
    const tabel = await screen.findByRole("table", { name: "Pemantauan integrasi rekanan" });
    periksaTabelRingkas(tabel, {
      tetap: ["Rekanan", "Status integrasi", "Aksi"],
      sembunyi: ["Sinkron terakhir berhasil", "Galat 24 jam"],
      label: ["Sinkron terakhir", "Galat 24 jam"],
    });
    const dl = tabel.querySelector(".rs-ringkas-ponsel");
    expect(dl?.textContent).toContain("Galat 24 jam3");
  });
});

// trace: TD-1700 (tabel galat integrasi di ponsel 390 px)
describe("tabel galat integrasi di ponsel", () => {
  test("Waktu dan Kode galat tetap; arah, HTTP, dan jenis pesan berlabel di bawah kode galat", async () => {
    const galat = [
      { occurred_at: "2027-03-01T02:30:00Z", direction: "inbound", message_type: "slot_changes", error_code: "1001", http_status: 422 },
      { occurred_at: "2027-03-01T02:00:00Z", direction: "inbound", message_type: "slot_snapshot", error_code: "1002", http_status: null },
    ];
    render(<DetailIntegrasiRekanan csrfToken="t" partnerId={A} klien={klienPalsu({ detail: vi.fn(() => ok(detail({ recent_errors: galat }))) })} />);
    const tabel = await screen.findByRole("table", { name: "Galat integrasi terbaru" });
    periksaTabelRingkas(tabel, { tetap: ["Waktu", "Kode galat"], sembunyi: ["Arah", "Jenis pesan", "HTTP"], label: ["Arah", "HTTP", "Jenis pesan"] });
    const [pertama, kedua] = [...tabel.querySelectorAll("tbody tr")];
    expect(pertama?.querySelector(".rs-sel-utama")?.textContent).toBe("1001ArahMasuk dari rekananHTTP422Jenis pesanPerubahan slot");
    // Negatif: galat tanpa status HTTP ditandai strip, bukan sel kosong.
    expect(kedua?.querySelector(".rs-ringkas-ponsel")?.textContent).toContain("HTTP-");
  });
});
