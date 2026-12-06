import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import { buatKlienKatalog, type ButirKatalog, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { formatRupiah, kelompokkan, teksLokasi } from "../../lib/katalog/model.ts";
import { KatalogKorporat } from "./KatalogKorporat.tsx";

afterEach(cleanup);

const butir = (o: Partial<ButirKatalog> = {}): ButirKatalog => ({
  catalog_item_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
  package_kind: "mass_mcu",
  service_name: "Paket MCU dasar",
  service_description: "Pemeriksaan fisik dan laboratorium dasar",
  partner_name: "Lab Uji",
  partner_city: "Jakarta Selatan",
  partner_province: "DKI Jakarta",
  onsite_available: false,
  unit_price_idr: 110000,
  min_participants: 10,
  max_participants: 50,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const klien = (daftar: KlienKatalog["daftar"]): KlienKatalog => ({ daftar });

describe("model katalog", () => {
  test("butir dikelompokkan per jenis paket dengan urutan tetap dan kelompok kosong disembunyikan", () => {
    const k = kelompokkan([
      butir({ catalog_item_id: "a", package_kind: "mass_lab" }),
      butir({ catalog_item_id: "b", package_kind: "mass_vaccination" }),
      butir({ catalog_item_id: "c", package_kind: "mass_lab" }),
    ]);
    expect(k.map((x) => x.kunci)).toEqual(["mass_vaccination", "mass_lab"]);
    expect(k[1]?.butir.map((x) => x.catalog_item_id)).toEqual(["a", "c"]);
    expect(kelompokkan([])).toEqual([]);
  });
  test("Rupiah dan lokasi", () => {
    expect(formatRupiah(110000)).toBe("Rp110.000");
    expect(formatRupiah(152)).toBe("Rp152");
    expect(teksLokasi(butir())).toBe("Lab Uji, Jakarta Selatan, DKI Jakarta");
    expect(teksLokasi(butir({ onsite_available: true }))).toContain("dapat juga di kantor perusahaan");
  });
});

describe("klien katalog", () => {
  test("memanggil GET /v1/corporate/catalog lewat BFF dan mengembalikan butir", async () => {
    const dipanggil: string[] = [];
    const fetchTiruan = vi.fn((r: Request) => {
      dipanggil.push(`${r.method} ${new URL(r.url).pathname}`);
      return Promise.resolve(
        new Response(JSON.stringify(amplopDaftar([butir()])), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );
    });
    const h = await buatKlienKatalog("c", { fetch: fetchTiruan as unknown as typeof fetch, basis: "http://bff.invalid/bff" }).daftar();
    expect(h.ok && h.data.length).toBe(1);
    expect(dipanggil).toEqual(["GET /bff/v1/corporate/catalog"]);
  });
  test("403 dan galat jaringan menjadi galat terkendali", async () => {
    const f403 = () => Promise.resolve(new Response(JSON.stringify(amplopGalat(RC.tidakDiizinkan)), { status: 403, headers: { "content-type": "application/json" } }));
    expect(await buatKlienKatalog("c", { fetch: f403, basis: "http://bff.invalid/bff" }).daftar()).toMatchObject({ ok: false, status: 403 });
    expect(await buatKlienKatalog("c", { fetch: () => Promise.reject(new Error("x")), basis: "http://bff.invalid/bff" }).daftar()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("KatalogKorporat", () => {
  test("menampilkan paket per jenis dengan satu harga per peserta, tanpa margin (KEPUTUSAN-736)", async () => {
    render(
      <KatalogKorporat
        csrfToken="c"
        klien={klien(() =>
          ok([butir(), butir({ catalog_item_id: "b", package_kind: "mass_vaccination", service_name: "Vaksin influenza", unit_price_idr: 57500, onsite_available: true })]),
        )}
      />,
    );
    const mcu = await screen.findByRole("table", { name: "Medical check-up (MCU)" });
    expect(within(mcu).getByText("Paket MCU dasar")).toBeTruthy();
    expect(within(mcu).getByText("Rp110.000")).toBeTruthy();
    expect(within(mcu).getByText("peserta 10–50 orang")).toBeTruthy();
    expect(within(mcu).getByText("Lab Uji, Jakarta Selatan, DKI Jakarta")).toBeTruthy();
    const vaksin = screen.getByRole("table", { name: "Vaksinasi" });
    expect(within(vaksin).getByText("Rp57.500")).toBeTruthy();
    expect(within(vaksin).getByText(/dapat juga di kantor perusahaan/)).toBeTruthy();
    expect(screen.queryByRole("table", { name: "Pemeriksaan lab" })).toBeNull();
    expect(document.body.textContent).not.toMatch(/margin/i);
    expect(screen.getAllByText("Harga per peserta").length).toBeGreaterThan(0);
    expect(screen.queryByText("Harga per paket")).toBeNull();
    expect(screen.getByText(/ditagih sebanyak peserta minimum/)).toBeTruthy();
  });
  test("katalog kosong menjelaskan keadaannya", async () => {
    render(<KatalogKorporat csrfToken="c" klien={klien(() => ok([]))} />);
    expect(await screen.findByText("Belum ada paket yang tersedia")).toBeTruthy();
  });
  test("perusahaan belum Aktif (403) menampilkan layar akses, bukan data", async () => {
    render(<KatalogKorporat csrfToken="c" klien={klien(() => Promise.resolve(galat(403, amplopGalat(RC.tidakDiizinkan))))} />);
    expect(await screen.findByText("Perusahaan Anda belum aktif")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
  test("akun atau perusahaan nonaktif (401 2004) menampilkan layar akun nonaktif", async () => {
    render(<KatalogKorporat csrfToken="c" klien={klien(() => Promise.resolve(galat(401, amplopGalat(RC.akunNonaktif))))} />);
    expect(await screen.findByText("Akun atau perusahaan Anda dinonaktifkan")).toBeTruthy();
  });
  test("sesi berakhir (401) mengalihkan ke login", async () => {
    const arahkan = vi.fn();
    render(<KatalogKorporat csrfToken="c" arahkan={arahkan} klien={klien(() => Promise.resolve(galat(401, null)))} />);
    await screen.findByText("Sesi berakhir");
    // Pengalihan dijalankan efek pasif Sesi401 setelah commit; findByText bisa selesai sebelum efek itu berjalan (TD-183).
    await waitFor(() => { expect(arahkan).toHaveBeenCalledWith("/auth/login"); });
  });
  test("galat lain (503) tampil sebagai pesan dan tidak menampilkan data lama", async () => {
    render(<KatalogKorporat csrfToken="c" klien={klien(() => Promise.resolve(galat(503, null)))} />);
    expect(await screen.findByText("Katalog tidak dapat dimuat")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});
