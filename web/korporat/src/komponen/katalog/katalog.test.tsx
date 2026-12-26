import { RC } from "@rs/api-client";
import { amplopDaftar, amplopGalat } from "@rs/api-client/testing";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { galat } from "../../lib/hr/klien.ts";
import { buatKlienKatalog, type ButirKatalog, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { formatRupiah, kelompokkan, teksLokasi } from "../../lib/katalog/model.ts";
import { IKON_JENIS_PAKET, KartuPaket, LABEL_CHIP_JENIS } from "./KartuPaket.tsx";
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
const klien = (daftar: KlienKatalog["daftar"], gambar: KlienKatalog["gambar"] = () => Promise.resolve(galat(404, null))): KlienKatalog => ({
  daftar,
  gambar,
});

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
    // Kartu paket gaya OTA per kelompok jenis (permintaan user 2026-12-07); kelompok = region berjudul h2.
    const mcu = await screen.findByRole("region", { name: "Medical check-up (MCU)" });
    expect(within(mcu).getByText("Paket MCU dasar")).toBeTruthy();
    expect(within(mcu).getByText("Rp110.000")).toBeTruthy();
    expect(within(mcu).getByText("10–50 peserta")).toBeTruthy();
    expect(within(mcu).getByText("Lab Uji")).toBeTruthy();
    expect(within(mcu).getByText("Jakarta Selatan, DKI Jakarta")).toBeTruthy();
    expect(within(mcu).getByRole("heading", { level: 3, name: "Paket MCU dasar" })).toBeTruthy();
    const pilih = within(mcu).getByRole("link", { name: "Pilih layanan Paket MCU dasar di Lab Uji" });
    expect(pilih.getAttribute("href")).toMatch(/^\/pesanan\/baru\?paket=/);
    expect(pilih.textContent).toBe("Pilih layanan");
    const vaksin = screen.getByRole("region", { name: "Vaksinasi" });
    expect(within(vaksin).getByText("Rp57.500")).toBeTruthy();
    expect(vaksin.textContent).toContain("Dapat di kantor perusahaan");
    expect(mcu.textContent).not.toContain("Dapat di kantor");
    expect(screen.queryByRole("region", { name: "Pemeriksaan lab" })).toBeNull();
    expect(screen.getAllByRole("article")).toHaveLength(2);
    expect(document.body.textContent).not.toMatch(/margin/i);
    expect(screen.getAllByText("Harga per peserta").length).toBeGreaterThan(0);
    expect(screen.queryByText("Harga per paket")).toBeNull();
    expect(screen.getByText(/ditagih sebanyak peserta minimum/)).toBeTruthy();
  });
  test("katalog kosong menjelaskan keadaannya", async () => {
    render(<KatalogKorporat csrfToken="c" klien={klien(() => ok([]))} />);
    expect(await screen.findByText("Belum ada layanan yang tersedia")).toBeTruthy();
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

describe("KartuPaket", () => {
  test("tanpa gambar: panel pengganti dengan ikon jenis paket (dekoratif); nama, rekanan, fakta, harga per peserta, aksi", () => {
    const { container } = render(<KartuPaket butir={butir({ onsite_available: true })} aksi={<a href="/x">Pilih layanan</a>} />);
    const kartu = screen.getByRole("article", { name: "Paket MCU dasar" });
    const media = container.querySelector(".kp-kartu-paket__media");
    expect(media?.getAttribute("data-gambar")).toBe("pengganti");
    expect(media?.querySelector("img")).toBeNull();
    expect(media?.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    expect(within(kartu).getByText("Lab Uji")).toBeTruthy();
    expect(within(kartu).getByText("Jakarta Selatan, DKI Jakarta")).toBeTruthy();
    const fakta = within(kartu).getByRole("list", { name: "Keterangan layanan" });
    expect(within(fakta).getAllByRole("listitem").map((l) => l.textContent)).toEqual(["10–50 peserta"]);
    // Chip gaya OTA di atas gambar: jenis paket (kiri atas) dan on-site (kiri bawah), terbaca lengkap oleh pembaca layar.
    expect(media?.querySelector(".kp-kartu-paket__chip--jenis")?.textContent).toBe("Jenis layanan: MCU");
    expect(media?.querySelector(".kp-kartu-paket__chip--onsite")?.textContent).toBe("Dapat di kantor perusahaan");
    expect(media?.querySelector(".kp-kartu-paket__pola")?.getAttribute("aria-hidden")).toBe("true");
    expect(within(kartu).getByText("Harga per peserta")).toBeTruthy();
    expect(within(kartu).getByText("Rp110.000")).toBeTruthy();
    expect(within(kartu).getByRole("link", { name: "Pilih layanan" })).toBeTruthy();
    expect(kartu.textContent).not.toMatch(/margin|Harga per paket/i);
  });

  test("dengan imageUrl: gambar dekoratif (alt kosong) menggantikan ikon; tanpa on-site tidak ada fakta on-site", () => {
    const { container } = render(<KartuPaket butir={butir()} imageUrl="/gambar/mcu.webp" headingLevel={2} aksi={<span>aksi</span>} />);
    const img = container.querySelector(".kp-kartu-paket__media img");
    expect(img?.getAttribute("src")).toBe("/gambar/mcu.webp");
    expect(img?.getAttribute("alt")).toBe("");
    expect(container.querySelector(".kp-kartu-paket__media svg")).toBeNull();
    expect(screen.getByRole("heading", { level: 2, name: "Paket MCU dasar" })).toBeTruthy();
    expect(container.querySelector(".kp-kartu-paket__chip--onsite")).toBeNull();
    expect(container.querySelector(".kp-kartu-paket__pola")).toBeNull();
    expect(container.querySelector(".kp-kartu-paket__chip--jenis")?.textContent).toBe("Jenis layanan: MCU");
  });

  test("setiap jenis paket punya ikon pengganti", () => {
    expect(Object.keys(IKON_JENIS_PAKET).sort()).toEqual(["mass_lab", "mass_mcu", "mass_vaccination"]);
    expect(Object.keys(LABEL_CHIP_JENIS).sort()).toEqual(["mass_lab", "mass_mcu", "mass_vaccination"]);
  });
});

describe("gambar paket di katalog (KEPUTUSAN-1471)", () => {
  const JALUR = "/v1/corporate/service-type-images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e";
  test("klien gambar: hanya path gambar paket yang sah diminta, dengan token CSRF; selain gambar ditolak", async () => {
    const dipanggil: { jalur: string; csrf: string | null }[] = [];
    const f = vi.fn((r: Request) => {
      dipanggil.push({ jalur: new URL(r.url).pathname, csrf: r.headers.get("x-csrf-token") });
      return Promise.resolve(new Response(new Uint8Array([0x89, 0x50]), { status: 200, headers: { "content-type": "image/png" } }));
    });
    const k = buatKlienKatalog("c", { fetch: f as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    expect((await k.gambar(JALUR)).ok).toBe(true);
    expect(dipanggil).toEqual([{ jalur: `/bff${JALUR}`, csrf: "c" }]);
    for (const salah of ["https://jahat.invalid/x.png", "/v1/corporate/catalog", `${JALUR}/../x`, "/v1/corporate/service-type-images/bukan-uuid"]) {
      expect(await k.gambar(salah)).toMatchObject({ ok: false, status: 404 });
    }
    expect(dipanggil).toHaveLength(1);
    const html = () => Promise.resolve(new Response("<b>x</b>", { status: 200, headers: { "content-type": "text/html" } }));
    expect((await buatKlienKatalog("c", { fetch: html, basis: "http://bff.invalid/bff" }).gambar(JALUR)).ok).toBe(false);
  });
  test("butir dengan image_url menampilkan foto dari URL objek; gambar gagal dibaca tetap memakai ilustrasi bawaan", async () => {
    globalThis.URL.createObjectURL = vi.fn(() => "blob:gambar-uji");
    globalThis.URL.revokeObjectURL = vi.fn();
    const baca = vi.fn((jalur: string) =>
      jalur === JALUR ? ok(new Blob([new Uint8Array([1])], { type: "image/png" })) : Promise.resolve(galat(404, null)),
    );
    const { container } = render(
      <KatalogKorporat
        csrfToken="c"
        klien={klien(
          () =>
            ok([
              butir({ image_url: JALUR }),
              butir({ catalog_item_id: "b", service_name: "Paket kedua", image_url: JALUR }),
              butir({ catalog_item_id: "c", service_name: "Paket ketiga", image_url: "/v1/corporate/service-type-images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2f" }),
            ]),
          baca,
        )}
      />,
    );
    await waitFor(() => {
      expect(container.querySelectorAll('.kp-kartu-paket__media[data-gambar="ada"]')).toHaveLength(2);
    });
    expect(container.querySelectorAll('.kp-kartu-paket__media[data-gambar="pengganti"]')).toHaveLength(1);
    expect(container.querySelector(".kp-kartu-paket__media img")?.getAttribute("src")).toBe("blob:gambar-uji");
    // Satu gambar per jenis layanan dibaca sekali walau dipakai dua kartu.
    expect(baca.mock.calls.filter(([j]) => j === JALUR)).toHaveLength(1);
  });
});
