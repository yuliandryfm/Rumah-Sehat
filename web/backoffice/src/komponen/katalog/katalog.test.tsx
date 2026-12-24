import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import {
  KODE_HARGA_BERUBAH,
  KODE_CSRF_DITOLAK,
  KODE_KODE_DIPAKAI,
  PESAN_MASTER_HANYA_SUPER_ADMIN,
  PESAN_PPN_HANYA_KEUANGAN,
  PESAN_PPN_TIDAK_ADA,
  buatKlienKatalog,
  galatKatalog,
  type KlienKatalog,
} from "../../lib/katalog/klien.ts";
import {
  HARGA_MAKS,
  formatRupiah,
  kodeTampakValid,
  labelJenisPaket,
  labelPerlakuanPpn,
  uraiHarga,
  uraiPeserta,
  teksKapasitas,
  type JenisLayanan,
  type LayananRekanan,
  type RekananPilihan,
} from "../../lib/katalog/model.ts";
import { PanelLayananRekanan } from "./PanelLayananRekanan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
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
  tax_treatment: null,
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
  min_participants: 10,
  max_participants: 50,
  price_effective_from: "2030-03-01T01:00:00Z",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) => Promise.resolve(galatKatalog(status, kode === undefined ? {} : amplopGalat(kode)));

function klien(o: Partial<KlienKatalog> = {}): KlienKatalog {
  return {
    daftarJenis: () => ok([jenis()]),
    buatJenis: () => ok(jenis()),
    ubahJenis: () => ok(jenis()),
    hapusJenis: () => ok({ removed: true }),
    aturPpn: () => ok(jenis({ tax_treatment: "taxable" })),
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
  test("peserta: bilangan bulat 1 sampai 100.000, selebihnya ditolak; kapasitas tampil 10–50 orang", () => {
    expect(uraiPeserta("1")).toBe(1);
    expect(uraiPeserta("100.000")).toBe(100000);
    for (const salah of ["", "0", "-1", "2,5", "100001", "abc"]) expect(uraiPeserta(salah)).toBeNull();
    expect(teksKapasitas(10, 50)).toBe("10–50 orang");
    expect(teksKapasitas(null, null)).toBe("-");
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
    expect(PESAN_MASTER_HANYA_SUPER_ADMIN).toContain("Super Admin");
    expect(galatKatalog(409, amplopGalat(KODE_KODE_DIPAKAI)).pesan).toContain("Kode jenis layanan sudah dipakai");
    expect(galatKatalog(409, amplopGalat(KODE_HARGA_BERUBAH)).pesan).toContain("Muat ulang");
    expect(galatKatalog(403, amplopGalat(RC.tidakDiizinkan)).pesan).toContain("Super Admin");
    expect(galatKatalog(500, null).pesan).toBe("Permintaan gagal. Coba lagi.");
  });
});

describe("klien", () => {
  test("memanggil BFF dengan token CSRF dan harga bilangan bulat", async () => {
    const dipanggil: { url: string; metode: string; csrf: string | null; badan: string }[] = [];
    const fetchTiruan = vi.fn(async (r: Request) => {
      dipanggil.push({ url: new URL(r.url).pathname, metode: r.method, csrf: r.headers.get("x-csrf-token"), badan: await r.text() });
      return new Response(JSON.stringify(amplop(layanan())), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    });
    const k = buatKlienKatalog("csrf-uji", { fetch: fetchTiruan as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.isiLayanan(ID_P, ID_J, 250000, 10, 50, true);
    expect(h.ok).toBe(true);
    expect(dipanggil[0]).toMatchObject({
      url: `/bff/backoffice/v1/partners/${ID_P}/services/${ID_J}`,
      metode: "PUT",
      csrf: "csrf-uji",
    });
    expect(JSON.parse(dipanggil[0]?.badan ?? "{}")).toEqual({ price_idr: 250000, min_participants: 10, max_participants: 50, onsite_available: true });
  });
  test("tanda PPN: PUT tax-treatment dengan CSRF; 403 bukan Keuangan dan 404 punya pesan sendiri, 403 CSRF tidak", async () => {
    const dipanggil: { url: string; metode: string; csrf: string | null; badan: string }[] = [];
    let jawab: { status: number; badan: unknown } = { status: 200, badan: amplop(jenis({ tax_treatment: "exempt" })) };
    const fetchTiruan = vi.fn(async (r: Request) => {
      dipanggil.push({ url: new URL(r.url).pathname, metode: r.method, csrf: r.headers.get("x-csrf-token"), badan: await r.text() });
      return new Response(JSON.stringify(jawab.badan), { status: jawab.status, headers: { "content-type": "application/json" } });
    });
    const k = buatKlienKatalog("csrf-uji", { fetch: fetchTiruan as unknown as typeof fetch, basis: "http://bff.invalid/bff" });
    const h = await k.aturPpn(ID_J, "exempt");
    expect(h).toMatchObject({ ok: true, data: { tax_treatment: "exempt" } });
    expect(dipanggil[0]).toMatchObject({ url: `/bff/backoffice/v1/service-types/${ID_J}/tax-treatment`, metode: "PUT", csrf: "csrf-uji" });
    expect(JSON.parse(dipanggil[0]?.badan ?? "{}")).toEqual({ tax_treatment: "exempt" });
    jawab = { status: 403, badan: amplopGalat(RC.tidakDiizinkan) };
    expect(await k.aturPpn(ID_J, "taxable")).toMatchObject({ ok: false, status: 403, pesan: PESAN_PPN_HANYA_KEUANGAN });
    jawab = { status: 403, badan: amplopGalat(KODE_CSRF_DITOLAK) };
    const csrf = await k.aturPpn(ID_J, "taxable");
    expect(csrf).toMatchObject({ ok: false, status: 403 });
    expect(csrf.ok ? "" : csrf.pesan).toContain("Muat ulang halaman");
    jawab = { status: 404, badan: amplopGalat(RC.tidakDitemukan) };
    expect(await k.aturPpn(ID_J, "taxable")).toMatchObject({ ok: false, status: 404, pesan: PESAN_PPN_TIDAK_ADA });
  });
  test("galat jaringan menjadi 503 terkendali", async () => {
    const k = buatKlienKatalog("csrf", { fetch: () => Promise.reject(new Error("mati")), basis: "http://bff.invalid/bff" });
    const h = await k.daftarRekanan();
    expect(h).toMatchObject({ ok: false, status: 503 });
  });
});

describe("PanelMasterLayanan PPN", () => {
  test("label tanda PPN: kosong berarti belum ditandai Keuangan (KEPUTUSAN-674, KEPUTUSAN-1140)", () => {
    expect(labelPerlakuanPpn("taxable")).toBe("Kena PPN");
    expect(labelPerlakuanPpn("exempt")).toBe("Bebas PPN");
    expect(labelPerlakuanPpn(null)).toBe("Belum ditandai Keuangan");
    expect(labelPerlakuanPpn(undefined)).toBe("Belum ditandai Keuangan");
  });
  test("kolom PPN menampilkan tanda tiap jenis layanan", async () => {
    const daftar = [
      jenis({ service_type_id: "a", name: "Kena", tax_treatment: "taxable" }),
      jenis({ service_type_id: "b", name: "Bebas", tax_treatment: "exempt" }),
      jenis({ service_type_id: "c", name: "Kosong", tax_treatment: null }),
    ];
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ daftarJenis: () => ok(daftar) })} />);
    const tabel = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(tabel).getByRole("columnheader", { name: "PPN" })).toBeTruthy();
    const baris = (nama: string) => within(tabel).getByText(nama).closest("tr") as HTMLElement;
    expect(within(baris("Kena")).getByText(/Kena PPN/)).toBeTruthy();
    expect(within(baris("Bebas")).getByText(/Bebas PPN/)).toBeTruthy();
    expect(within(baris("Kosong")).getByText(/Belum ditandai Keuangan/)).toBeTruthy();
  });
});

describe("PanelMasterLayanan tanda PPN oleh Keuangan (TD-341)", () => {
  const daftar = [
    jenis({ service_type_id: "a", name: "Kena", tax_treatment: "taxable" }),
    jenis({ service_type_id: "c", name: "Kosong", tax_treatment: null }),
  ];
  test("Keuangan melihat Atur PPN tanpa formulir dan aksi tulis master; Super Admin sebaliknya; peran lain hanya membaca", async () => {
    const { unmount } = render(<PanelMasterLayanan csrfToken="c" superAdmin={false} keuangan klien={klien({ daftarJenis: () => ok(daftar) })} />);
    const tabel = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(tabel).getByRole("button", { name: "Atur PPN Kosong" })).toBeTruthy();
    expect(within(tabel).queryByRole("button", { name: "Ubah Kosong" })).toBeNull();
    expect(within(tabel).queryByRole("button", { name: "Hapus Kosong" })).toBeNull();
    expect(screen.queryByRole("form", { name: "Tambah jenis layanan" })).toBeNull();
    unmount();
    const r2 = render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ daftarJenis: () => ok(daftar) })} />);
    const t2 = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(t2).queryByRole("button", { name: "Atur PPN Kosong" })).toBeNull();
    expect(within(t2).getByRole("button", { name: "Ubah Kosong" })).toBeTruthy();
    expect(screen.getByRole("form", { name: "Tambah jenis layanan" })).toBeTruthy();
    r2.unmount();
    render(<PanelMasterLayanan csrfToken="c" superAdmin={false} keuangan={false} klien={klien({ daftarJenis: () => ok(daftar) })} />);
    const t3 = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(t3).queryByRole("columnheader", { name: "Aksi" })).toBeNull();
    expect(within(t3).queryAllByRole("button")).toHaveLength(0);
    expect(screen.queryByRole("form")).toBeNull();
  });
  test("jenis belum ditandai: simpan tanpa pilihan ditolak di layar; memilih Bebas PPN lalu simpan memanggil API dan memuat ulang", async () => {
    let muatan = daftar;
    const atur = vi.fn((id: string, p: "taxable" | "exempt") => {
      muatan = daftar.map((j) => (j.service_type_id === id ? { ...j, tax_treatment: p } : j));
      return ok(jenis({ service_type_id: id, tax_treatment: p }));
    });
    render(<PanelMasterLayanan csrfToken="c" superAdmin={false} keuangan klien={klien({ daftarJenis: () => ok(muatan), aturPpn: atur })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Atur PPN Kosong" }));
    const dialog = await screen.findByRole("dialog", { name: "Atur PPN Kosong" });
    expect(within(dialog).getByText("Belum ditandai Keuangan")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tanda PPN" }));
    expect(await within(dialog).findByText("Pilih Kena PPN atau Bebas PPN.")).toBeTruthy();
    expect(atur).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("radio", { name: "Bebas PPN" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tanda PPN" }));
    await waitFor(() => {
      expect(atur).toHaveBeenCalledWith("c", "exempt");
    });
    expect(await screen.findByText("Tanda PPN Kosong disimpan: Bebas PPN.")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    const baris = within(screen.getByRole("table")).getByText("Kosong").closest("tr") as HTMLElement;
    expect(within(baris).getByText(/Bebas PPN/)).toBeTruthy();
  });
  test("pilihan awal mengikuti tanda sekarang; 403 dari server tampil di dialog tanpa menutupnya dan tanpa mengubah daftar", async () => {
    const atur = vi.fn(() => gagal(403, RC.tidakDiizinkan).then((g) => ({ ...g, pesan: PESAN_PPN_HANYA_KEUANGAN })));
    render(<PanelMasterLayanan csrfToken="c" superAdmin={false} keuangan klien={klien({ daftarJenis: () => ok(daftar), aturPpn: atur })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Atur PPN Kena" }));
    const dialog = await screen.findByRole("dialog", { name: "Atur PPN Kena" });
    expect(within(dialog).getByRole<HTMLInputElement>("radio", { name: "Kena PPN" }).checked).toBe(true);
    fireEvent.click(within(dialog).getByRole("radio", { name: "Bebas PPN" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan tanda PPN" }));
    expect(await within(dialog).findByText(PESAN_PPN_HANYA_KEUANGAN)).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "Atur PPN Kena" })).toBeTruthy();
    const baris = within(screen.getByRole("table")).getByText("Kena").closest("tr") as HTMLElement;
    expect(within(baris).getByText(/Kena PPN/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("PanelMasterLayanan", () => {
  test("menampilkan daftar dan menambah jenis layanan", async () => {
    const buat = vi.fn(() => ok(jenis({ code: "lab_dasar", name: "Panel lab" })));
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ buatJenis: buat })} />);
    const tabel = await screen.findByRole("table", { name: "Jenis layanan di master" });
    expect(within(tabel).getByText("Paket MCU dasar")).toBeTruthy();
    // Lencana di kolom Jenis paket + teks ponsel di bawah nama (TD-341).
    expect(within(tabel).getAllByText(/MCU massal/)).toHaveLength(2);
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
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ buatJenis: buat })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "Salah-Kode" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText(/Kode: huruf kecil/)).toBeTruthy();
    expect(screen.getByText("Nama wajib diisi.")).toBeTruthy();
    expect(buat).not.toHaveBeenCalled();
  });
  test("penolakan 403 oleh server ditampilkan jelas: hanya Super Admin yang menulis master", async () => {
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ buatJenis: () => gagal(403, RC.tidakDiizinkan) })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "lab_dasar" } });
    fireEvent.change(screen.getByLabelText(/^Nama/), { target: { value: "Panel lab" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText("Belum diizinkan")).toBeTruthy();
    expect(screen.getByText(PESAN_MASTER_HANYA_SUPER_ADMIN)).toBeTruthy();
  });
  test("kode ganda 3501 dan daftar kosong", async () => {
    const { unmount } = render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ daftarJenis: () => ok([]) })} />);
    expect(await screen.findByText("Belum ada jenis layanan")).toBeTruthy();
    unmount();
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ buatJenis: () => gagal(409, KODE_KODE_DIPAKAI) })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText(/^Kode/), { target: { value: "mcu_dasar" } });
    fireEvent.change(screen.getByLabelText(/^Nama/), { target: { value: "Paket" } });
    fireEvent.click(screen.getByRole("button", { name: "Tambah jenis layanan" }));
    expect(await screen.findByText(/Kode jenis layanan sudah dipakai/)).toBeTruthy();
  });
  test("hapus wajib beralasan", async () => {
    const hapus = vi.fn(() => ok({ removed: true }));
    render(<PanelMasterLayanan csrfToken="c" superAdmin keuangan={false} klien={klien({ hapusJenis: hapus })} />);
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
    // Satuan harga per peserta (KEPUTUSAN-736 mengganti KEPUTUSAN-575 per paket): petunjuk tidak boleh menyebut per paket.
    expect(screen.getByText(/Harga untuk satu peserta/)).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/satu harga untuk satu paket/i);
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: ID_J } });
    fireEvent.change(screen.getByLabelText(/Harga rekanan per peserta \(Rupiah\)/), { target: { value: "275.000" } });
    fireEvent.change(screen.getByLabelText("Peserta minimum per paket"), { target: { value: "5" } });
    fireEvent.change(screen.getByLabelText("Peserta maksimum per paket"), { target: { value: "40" } });
    fireEvent.click(screen.getByLabelText(/on-site/));
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    await waitFor(() => {
      expect(isi).toHaveBeenCalledWith(ID_P, ID_J, 275000, 5, 40, true);
    });
    expect(await screen.findByText("Layanan tersimpan dengan harga rekanan Rp275.000.")).toBeTruthy();
  });
  // trace: TD-1542 (layanan rekanan di ponsel 390 px: nama layanan, lalu harga dan rincian berlabel, aksi satu baris penuh)
  test("ponsel: varian aksi-bawah; harga per peserta paling atas di ringkasan, lalu jenis paket, on-site, dan kapasitas", async () => {
    render(<PanelLayananRekanan csrfToken="c" klien={klien({})} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    const tabel = await screen.findByRole("table", { name: "Layanan Lab Uji" });
    periksaTabelRingkas(tabel, {
      tetap: ["Layanan", "Aksi"],
      sembunyi: ["Jenis paket korporat", "On-site", "Harga rekanan per peserta", "Peserta"],
      label: ["Harga per peserta", "Jenis paket", "On-site", "Peserta"],
      aksiBawah: true,
    });
    expect(within(tabel).getAllByRole("button", { name: "Cabut Paket MCU dasar" })).toHaveLength(1);
  });
  test("harga tidak sah dan jenis kosong ditolak di layar", async () => {
    const isi = vi.fn(() => ok(layanan()));
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ isiLayanan: isi })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: ID_J } });
    fireEvent.change(screen.getByLabelText(/Harga rekanan per peserta \(Rupiah\)/), { target: { value: "-5" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    expect(await screen.findByText(/Harga harus bilangan bulat Rupiah/)).toBeTruthy();
    expect(isi).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    expect(await screen.findByText("Pilih jenis layanan.")).toBeTruthy();
  });
  test("peserta minimum 0, maksimum di bawah minimum, dan isian kosong ditolak di layar", async () => {
    const isi = vi.fn(() => ok(layanan()));
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ isiLayanan: isi })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Jenis layanan"), { target: { value: ID_J } });
    fireEvent.change(screen.getByLabelText(/Harga rekanan per peserta \(Rupiah\)/), { target: { value: "1000" } });
    const kirim = () => fireEvent.click(screen.getByRole("button", { name: "Simpan layanan" }));
    for (const [min, maks, pesan] of [
      ["0", "10", /bilangan bulat 1 sampai 100\.000/],
      ["", "10", /bilangan bulat 1 sampai 100\.000/],
      ["10", "9", /tidak boleh lebih kecil/],
      ["10", "100001", /bilangan bulat 1 sampai 100\.000/],
    ] as const) {
      fireEvent.change(screen.getByLabelText("Peserta minimum per paket"), { target: { value: min } });
      fireEvent.change(screen.getByLabelText("Peserta maksimum per paket"), { target: { value: maks } });
      kirim();
      expect(await screen.findByText(pesan)).toBeTruthy();
    }
    expect(isi).not.toHaveBeenCalled();
  });
  test("rekanan tanpa margin diberi tahu belum tampil di katalog; margin tidak pernah ditampilkan", async () => {
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ daftarRekanan: () => ok([rekanan({ margin_configured: false })]) })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    expect(await screen.findByText("Rekanan belum tampil di katalog HR")).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/persen|%/i);
  });
  test("403 dari server ditampilkan sebagai galat tanpa mengubah tampilan data", async () => {
    render(<PanelLayananRekanan csrfToken="c" klien={klien({ layananRekanan: () => gagal(403, RC.tidakDiizinkan) })} />);
    fireEvent.change(await screen.findByLabelText("Rekanan"), { target: { value: ID_P } });
    expect(await screen.findByText(/Hanya Super Admin yang dapat mengelola layanan dan harga rekanan/)).toBeTruthy();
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
