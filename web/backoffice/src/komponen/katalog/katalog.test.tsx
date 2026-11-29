import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import {
  KODE_HARGA_BERUBAH,
  KODE_KODE_DIPAKAI,
  KODE_MASTER_BELUM_DIIZINKAN,
  buatKlienKatalog,
  galatKatalog,
  type KlienKatalog,
} from "../../lib/katalog/klien.ts";
import {
  HARGA_MAKS,
  formatRupiah,
  kodeTampakValid,
  labelJenisPaket,
  uraiHarga,
  type JenisLayanan,
  type LayananRekanan,
  type RekananPilihan,
} from "../../lib/katalog/model.ts";
import { PanelLayananRekanan } from "./PanelLayananRekanan.tsx";
import { PanelMasterLayanan } from "./PanelMasterLayanan.tsx";

afterEach(cleanup);

const ID_J = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_P = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const ID_O = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";

const jenis = (o: Partial<JenisLayanan> = {}): JenisLayanan => ({
  service_type_id: ID_J,
  code: "mcu_dasar",
  name: "Paket MCU dasar",
  description: "Isi paket",
  package_kind: "mass_mcu",
  created_at: "2030-03-01T01:00:00Z",
  updated_at: "2030-03-01T01:00:00Z",
  ...o,
});
const rekanan = (o: Partial<RekananPilihan> = {}): RekananPilihan => ({
  partner_id: ID_P,
  display_name: "Lab Uji",
  partner_type: "lab",
  city_name: "Jakarta Selatan",
  lifecycle_status: "active",
  margin_configured: true,
  ...o,
});
const layanan = (o: Partial<LayananRekanan> = {}): LayananRekanan => ({
  offer_id: ID_O,
  service_type_id: ID_J,
  code: "mcu_dasar",
  name: "Paket MCU dasar",
  package_kind: "mass_mcu",
  onsite_available: true,
  price_idr: 250000,
  price_effective_from: "2030-03-01T01:00:00Z",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatKatalog(status, kode === undefined ? {} : { response_code: kode }));

function klien(o: Partial<KlienKatalog> = {}): KlienKatalog {
  return {
    daftarJenis: () => ok([jenis()]),
    buatJenis: () => ok(jenis()),
    ubahJenis: () => ok(jenis()),
    hapusJenis: () => ok({ removed: true }),
    daftarRekanan: () => ok([rekanan()]),
    layananRekanan: () => ok([layanan()]),
    isiLayanan: () => ok(layanan()),
    cabutLayanan: () => ok({ removed: true }),
    ...o,
  };
}

describe("model", () => {
  test("harga: bilangan bulat Rupiah, titik pemisah ribuan boleh, selebihnya ditolak", () => {
    expect(uraiHarga("250000")).toBe(250000);
    expect(uraiHarga(" 250.000 ")).toBe(250000);
    expect(uraiHarga("0")).toBe(0);
    expect(uraiHarga(String(HARGA_MAKS))).toBe(HARGA_MAKS);
    for (const salah of ["", "abc", "-5", "1,5", "12.5e3", String(HARGA_MAKS + 1), "1".repeat(13)]) {
      expect(uraiHarga(salah)).toBeNull();
    }
  });
  test("Rupiah tampil dengan titik pemisah ribuan", () => {
    expect(formatRupiah(0)).toBe("Rp0");
    expect(formatRupiah(110000)).toBe("Rp110.000");
    expect(formatRupiah(1234567)).toBe("Rp1.234.567");
  });
  test("kode jenis layanan mengikuti aturan server", () => {
    expect(kodeTampakValid("mcu_dasar")).toBe(true);
    for (const salah of ["", "Mcu", "1mcu", "mcu-dasar", "mcu_12345", "a".repeat(65)]) expect(kodeTampakValid(salah)).toBe(false);
  });
  test("label jenis paket: kosong berarti bukan paket korporat", () => {
    expect(labelJenisPaket(null)).toBe("Bukan paket korporat");
    expect(labelJenisPaket("mass_lab")).toBe("Lab massal");
  });
  test("pesan galat dipilih dari kode, bukan dari isi respons", () => {
    expect(galatKatalog(403, { response_code: KODE_MASTER_BELUM_DIIZINKAN, detail: "rahasia" }).pesan).toContain("belum diizinkan mengelola");
    expect(galatKatalog(409, { response_code: KODE_KODE_DIPAKAI }).pesan).toContain("Kode jenis layanan sudah dipakai");
    expect(galatKatalog(409, { response_code: KODE_HARGA_BERUBAH }).pesan).toContain("Muat ulang");
    expect(galatKatalog(403, { response_code: "4030001" }).pesan).toContain("Verifikator");
    expect(galatKatalog(500, null).pesan).toBe("Permintaan gagal. Coba lagi.");
  });
});

describe("klien", () => {
  test("memanggil BFF dengan token CSRF dan harga bilangan bulat", async () => {
    const dipanggil: { url: string; metode: string; csrf: string | null; badan: string }[] = [];
    const fetchTiruan = vi.fn(async (r: Request) => {
      dipanggil.push({ url: new URL(r.url).pathname, metode: r.method, csrf: r.headers.get("x-csrf-token"), badan: await r.text() });
      return new Response(JSON.stringify({ response_code: "2000000", data: layanan() }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    });
    const k = buatKlienKatalog("csrf-uji", { fetch: fetchTiruan as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.isiLayanan(ID_P, ID_J, 250000, true);
    expect(h.ok).toBe(true);
    expect(dipanggil[0]).toMatchObject({
      url: `/bff/backoffice/v1/partners/${ID_P}/services/${ID_J}`,
      metode: "PUT",
      csrf: "csrf-uji",
    });
    expect(JSON.parse(dipanggil[0]?.badan ?? "{}")).toEqual({ price_idr: 250000, onsite_available: true });
  });
  test("galat jaringan menjadi 503 terkendali", async () => {
    const k = buatKlienKatalog("csrf", { fetch: () => Promise.reject(new Error("mati")), basis: "http://bff.invalid/bff" });
    const h = await k.daftarRekanan();
    expect(h).toMatchObject({ ok: false, status: 503 });
  });
});

describe("PanelMasterLayanan", () => {
  test("menampilkan daftar dan menambah jenis layanan", async () => {
    const buat = vi.fn(() => ok(jenis({ code: "lab_dasar", name: "Panel lab" })));
    render(<PanelMasterLayanan csrfToken="c" klien={klien({ buatJenis: buat })} />);
    const tabel = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(tabel).getByText("Paket MCU dasar")).toBeTruthy();
    expect(within(tabel).getByText(/MCU massal/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "lab_dasar" } });
    fireEvent.change(screen.getByLabelText(/^Nama/), { target: { value: "Panel lab" } });
    fireEvent.change(screen.getByLabelText("Jenis paket korporat"), { target: { value: "mass_lab" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    await waitFor(() => {
      expect(buat).toHaveBeenCalledWith("lab_dasar", { name: "Panel lab", description: "", package_kind: "mass_lab" });
    });
    expect(await screen.findByText("Jenis layanan ditambahkan.")).toBeTruthy();
  });
  test("isian tidak valid ditolak di layar tanpa memanggil server", async () => {
    const buat = vi.fn(() => ok(jenis()));
    render(<PanelMasterLayanan csrfToken="c" klien={klien({ buatJenis: buat })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "Salah-Kode" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText(/Kode: huruf kecil/)).toBeTruthy();
    expect(screen.getByText("Nama wajib diisi.")).toBeTruthy();
    expect(buat).not.toHaveBeenCalled();
  });
  test("penolakan 4030501 (pengelola belum ditetapkan) ditampilkan jelas, bukan galat umum", async () => {
    render(<PanelMasterLayanan csrfToken="c" klien={klien({ buatJenis: () => gagal(403, KODE_MASTER_BELUM_DIIZINKAN) })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "lab_dasar" } });
    fireEvent.change(screen.getByLabelText(/^Nama/), { target: { value: "Panel lab" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText("Belum diizinkan")).toBeTruthy();
    expect(screen.getByText(/Peran yang berhak mengelolanya belum ditetapkan/)).toBeTruthy();
  });
  test("kode ganda 4090501 dan daftar kosong", async () => {
    const { unmount } = render(<PanelMasterLayanan csrfToken="c" klien={klien({ daftarJenis: () => ok([]) })} />);
    expect(await screen.findByText("Belum ada jenis layanan")).toBeTruthy();
    unmount();
    render(<PanelMasterLayanan csrfToken="c" klien={klien({ buatJenis: () => gagal(409, KODE_KODE_DIPAKAI) })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "mcu_dasar" } });
    fireEvent.change(screen.getByLabelText(/^Nama/), { target: { value: "Paket" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText(/Kode jenis layanan sudah dipakai/)).toBeTruthy();
  });
  test("hapus wajib beralasan", async () => {
    const hapus = vi.fn(() => ok({ removed: true }));
    render(<PanelMasterLayanan csrfToken="c" klien={klien({ hapusJenis: hapus })} />);
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Hapus Paket MCU dasar" }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus jenis layanan" }));
    expect(await within(dialog).findByText(/Alasan wajib diisi/)).toBeTruthy();
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText(/Alasan/), { target: { value: "Tidak dipakai" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus jenis layanan" }));
    await waitFor(() => {
      expect(hapus).toHaveBeenCalledWith(ID_J, "Tidak dipakai");
    });
  });
});

describe("PanelLayananRekanan", () => {
  test("memilih rekanan, mengisi harga, dan menyimpan", async () => {
    const isi = vi.fn(() => ok(layanan()));
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ isiLayanan: isi })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    await screen.findByRole("table", { name: "Layanan Lab Uji" });
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: ID_J } });
    fireEvent.change(screen.getByLabelText(/Harga rekanan \(Rupiah\)/), { target: { value: "275.000" } });
    fireEvent.click(screen.getByLabelText(/on-site/));
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    await waitFor(() => {
      expect(isi).toHaveBeenCalledWith(ID_P, ID_J, 275000, true);
    });
    expect(await screen.findByText("Layanan tersimpan dengan harga rekanan Rp275.000.")).toBeTruthy();
  });
  test("harga tidak sah dan jenis kosong ditolak di layar", async () => {
    const isi = vi.fn(() => ok(layanan()));
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ isiLayanan: isi })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: ID_J } });
    fireEvent.change(screen.getByLabelText(/Harga rekanan \(Rupiah\)/), { target: { value: "-5" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    expect(await screen.findByText(/Harga harus bilangan bulat Rupiah/)).toBeTruthy();
    expect(isi).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    expect(await screen.findByText("Pilih jenis layanan.")).toBeTruthy();
  });
  test("rekanan tanpa margin diberi tahu belum tampil di katalog; margin tidak pernah ditampilkan", async () => {
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ daftarRekanan: () => ok([rekanan({ margin_configured: false })]) })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    expect(await screen.findByText("Rekanan belum tampil di katalog HR")).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/persen|%/i);
  });
  test("403 dari server ditampilkan sebagai galat tanpa mengubah tampilan data", async () => {
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ layananRekanan: () => gagal(403, "4030001") })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    expect(await screen.findByText(/tidak memiliki sub-peran Verifikator/)).toBeTruthy();
  });
  test("mencabut layanan wajib beralasan; belum ada rekanan = pesan kosong", async () => {
    const cabut = vi.fn(() => ok({ removed: true }));
    const { unmount } = render(<PanelLayananRekanan csrfToken="c" klien={klien({ cabutLayanan: cabut })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    await screen.findByRole("table");
    fireEvent.click(screen.getByRole("button", { name: "Cabut Paket MCU dasar" }));
    const dialog = await screen.findByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText(/Alasan/), { target: { value: "Rekanan berhenti" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cabut layanan" }));
    await waitFor(() => {
      expect(cabut).toHaveBeenCalledWith(ID_P, ID_J, "Rekanan berhenti");
    });
    unmount();
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ daftarRekanan: () => ok([]) })} />);
    expect(await screen.findByText("Belum ada rekanan")).toBeTruthy();
  });
});
