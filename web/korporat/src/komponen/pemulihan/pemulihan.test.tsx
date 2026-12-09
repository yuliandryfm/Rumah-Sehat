import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import * as halaman from "../../app/(terautentikasi)/kelola-hr/pemulihan-akses/page.tsx";
import { galat as galatHr } from "../../lib/hr/klien.ts";
import { buatKlienPemulihan, galatPemulihan, type DaftarPemulihan, type KlienPemulihan, type PermintaanRekan } from "../../lib/pemulihan/klien.ts";
import { JALUR_PEMULIHAN, TEKS, URL_MASUK_ULANG } from "../../lib/pemulihan/model.ts";
import { KUNCI_NIAT, UMUR_NIAT_MS, simpanNiat } from "../../lib/pemulihan/niat.ts";
import { hashSubjek } from "../../lib/server/subjek.ts";
import { GalatAkses } from "../hr/GalatAkses.tsx";
import { KelolaHr } from "../hr/KelolaHr.tsx";
import { KerangkaKorporat } from "../KerangkaKorporat.tsx";
import { BannerPemulihan } from "./BannerPemulihan.tsx";
import { HalamanPemulihan } from "./HalamanPemulihan.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));

const ID_A = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const ID_B = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
const ID_C = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d";
const ID_MILIK = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e";
const SUBJEK = hashSubjek("sub-hr-saksi");
const SUBJEK_LAIN = hashSubjek("sub-hr-lain");
const T0 = 1_800_000_000_000;
const jam = () => T0 + 1_000;

const rekan = (o: Partial<PermintaanRekan> & Pick<PermintaanRekan, "request_id">): PermintaanRekan => ({
  created_at: "2027-03-01T03:00:00Z",
  requester: "Budi Santoso",
  status: "new",
  ...o,
});
const DAFTAR: DaftarPemulihan = {
  awaiting_my_response: [rekan({ request_id: ID_A }), rekan({ request_id: ID_B, requester: "s***@contoh.id", status: "verified" })],
  confirmed_by_me: [rekan({ request_id: ID_C, requester: "Rina Wati", status: "approved" })],
  my_open_requests: [{ request_id: ID_MILIK, created_at: "2027-03-01T03:00:00Z", status: "awaiting_verification" }],
};
const KOSONG: DaftarPemulihan = { awaiting_my_response: [], confirmed_by_me: [], my_open_requests: [] };

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) =>
  Promise.resolve(galatPemulihan(status, kode === undefined ? {} : amplopGalat(kode)));

function klien(o: Partial<KlienPemulihan> = {}, daftar: DaftarPemulihan = DAFTAR) {
  const k = {
    daftar: vi.fn<KlienPemulihan["daftar"]>(() => ok(daftar)),
    jawab: vi.fn<KlienPemulihan["jawab"]>(() => ok(null)),
    batalkan: vi.fn<KlienPemulihan["batalkan"]>(() => ok(null)),
  };
  Object.assign(k, o);
  return k;
}

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(() => {
  cleanup();
  jalur.nilai = "/";
  window.sessionStorage.clear();
  window.history.replaceState(null, "", "/");
});

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const kartu = (id: string): HTMLElement => {
  const el = screen.getByText(`ID ${id}`, { exact: false }).closest("li");
  if (el === null) throw new Error(`kartu ${id} tidak ada`);
  return el;
};

const niatTersimpan = () => window.sessionStorage.getItem(KUNCI_NIAT);

/**
 * Menuntaskan pekerjaan React dan janji tiruan tanpa tenggat jam dinding (review keamanan P7 N-3): klien tiruan
 * langsung selesai, jadi urutan microtask dan macrotask tetap sama berapa pun beban host. `findBy*`/`waitFor` dipakai
 * sebelumnya punya tenggat 1 detik dan gagal bila host lambat. Jumlah putaran cukup untuk rantai terpanjang (klik,
 * POST, muat ulang daftar, efek pengalihan) termasuk klien sungguhan dengan `Response` tiruan.
 */
async function tuntas(): Promise<void> {
  for (let i = 0; i < 20; i++) {
    await act(async () => {
      await new Promise<void>((r) => {
        setTimeout(r, 0);
      });
    });
  }
}
async function peranTuntas(...a: Parameters<typeof screen.getByRole>): Promise<HTMLElement> {
  await tuntas();
  return screen.getByRole(...a);
}
async function teksTuntas(...a: Parameters<typeof screen.getByText>): Promise<HTMLElement> {
  await tuntas();
  return screen.getByText(...a);
}
async function semuaPeranTuntas(...a: Parameters<typeof screen.getAllByRole>): Promise<HTMLElement[]> {
  await tuntas();
  return screen.getAllByRole(...a);
}

function halamanUji(k: KlienPemulihan, o: { arahkan?: (url: string) => void; subjek?: string; sekarang?: () => number } = {}) {
  return render(
    <HalamanPemulihan csrfToken="t" subjek={o.subjek ?? SUBJEK} klien={k} arahkan={o.arahkan ?? vi.fn()} sekarang={o.sekarang ?? jam} />,
  );
}

// trace: rancangan A32-T15 K-02, §3.3, P7a; R2.6 (banner pemilik)
describe("BannerPemulihan (P7a)", () => {
  test("pemilik: peringatan, waktu WIB, status, saran; rekan: jumlah menunggu dan tautan ke halaman rekan", async () => {
    render(<BannerPemulihan csrfToken="t" klien={klien()} />);
    const pemilik = await teksTuntas(TEKS.bannerPemilik);
    const kotak = pemilik.closest(".rs-alert");
    expect(kotak?.textContent).toMatch(/Dibuat .+ WIB\. Status: !?Menunggu verifikasi/);
    expect(kotak?.textContent).toContain(TEKS.saranPemilik);
    expect(screen.getByRole("button", { name: "Batalkan permintaan" })).toBeDefined();
    expect(screen.getByText("2 permintaan pemulihan rekan menunggu jawaban Anda")).toBeDefined();
    expect(screen.getByRole("link", { name: "Lihat permintaan" }).getAttribute("href")).toBe(JALUR_PEMULIHAN);
    // Tanpa tombol jawab di banner: konfirmasi rekan hanya di halaman rekan.
    expect(screen.queryByRole("button", { name: "Konfirmasi" })).toBeNull();
  });

  test("daftar kosong: banner tidak tampil", async () => {
    const k = klien({}, KOSONG);
    const { container } = render(<BannerPemulihan csrfToken="t" klien={k} />);
    await tuntas();
    expect(k.daftar).toHaveBeenCalledTimes(1);
    expect(container.textContent).toBe("");
  });

  test.each([
    ["403 perusahaan belum Aktif", () => gagal(403)],
    ["401 2007 aktivasi diproses", () => gagal(401, RC.aktivasiDiproses)],
    ["401 sesi berakhir", () => gagal(401, RC.belumLogin)],
    ["503 / jaringan", () => gagal(503)],
  ])("NEGATIF %s saat memuat: banner tidak tampil, tanpa pengalihan", async (_n, daftar) => {
    const arahkan = vi.fn();
    const k = klien({ daftar: vi.fn(daftar) });
    const { container } = render(<BannerPemulihan csrfToken="t" klien={k} arahkan={arahkan} />);
    await tuntas();
    expect(k.daftar).toHaveBeenCalledTimes(1);
    await act(async () => {
      await Promise.resolve();
    });
    expect(container.textContent).toBe("");
    expect(arahkan).not.toHaveBeenCalled();
  });

  test("diambil ulang saat path berubah, tanpa polling; tidak dirender di halaman rekan sendiri", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "setTimeout"] });
    try {
      const k = klien();
      const { rerender } = render(<BannerPemulihan csrfToken="t" klien={k} />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(k.daftar).toHaveBeenCalledTimes(1);
      await act(async () => {
        vi.advanceTimersByTime(10 * 60 * 1000);
        await Promise.resolve();
      });
      expect(k.daftar).toHaveBeenCalledTimes(1);
      jalur.nilai = "/kelola-hr";
      rerender(<BannerPemulihan csrfToken="t" klien={k} />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(k.daftar).toHaveBeenCalledTimes(2);
      jalur.nilai = JALUR_PEMULIHAN;
      rerender(<BannerPemulihan csrfToken="t" klien={k} />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(k.daftar).toHaveBeenCalledTimes(2);
      expect(screen.queryByText(TEKS.bannerPemilik)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  test("pembatalan pemilik: panel sebaris menerima fokus, Batal mengembalikan fokus tanpa API; Ya, batalkan → 200", async () => {
    const k = klien();
    render(<BannerPemulihan csrfToken="t" klien={k} />);
    const tombol = await peranTuntas("button", { name: "Batalkan permintaan" });
    tombol.focus();
    fireEvent.click(tombol);
    const panel = await peranTuntas("group", { name: TEKS.judulPanelBatal });
    await waitFor(() => { expect(document.activeElement).toBe(panel); });
    fireEvent.click(within(panel).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("group")).toBeNull();
    await waitFor(() => { expect(document.activeElement).toBe(tombol); });
    expect(k.batalkan).not.toHaveBeenCalled();

    k.daftar.mockImplementation(() => ok(KOSONG));
    fireEvent.click(tombol);
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, batalkan" }));
    expect(await teksTuntas("Permintaan dibatalkan.")).toBeDefined();
    expect(k.batalkan).toHaveBeenCalledExactlyOnceWith(ID_MILIK);
    expect(k.jawab).not.toHaveBeenCalled();
    await tuntas();
    expect(screen.queryByText(TEKS.bannerPemilik)).toBeNull();
  });

  test.each([
    [409, RC.konflikStatus, "Permintaan ini sudah selesai atau sudah Anda jawab."],
    [404, RC.tidakDitemukan, "Data tidak ditemukan."],
  ])("pembatalan pemilik %i → pesan dari kode, daftar dimuat ulang", async (status, kode, pesan) => {
    const k = klien({ batalkan: vi.fn(() => gagal(status, kode)) });
    render(<BannerPemulihan csrfToken="t" klien={k} />);
    fireEvent.click(await peranTuntas("button", { name: "Batalkan permintaan" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, batalkan" }));
    expect((await peranTuntas("alert")).textContent).toContain(pesan);
    await tuntas();
    expect(k.daftar).toHaveBeenCalledTimes(2);
  });
});

// trace: rancangan A32-T15 K-01, §3.3, P7a/P7b; ADR-032 7.3 J1; KEPUTUSAN-1070 (K-11)
describe("HalamanPemulihan: daftar dan aksi (P7a/P7b)", () => {
  test("instruksi J1 verbatim ADR di atas daftar; tiga bagian; identitas dari data akun; status berteks", async () => {
    halamanUji(klien());
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Permintaan pemulihan rekan");
    expect(
      screen.getByText(
        "Hubungi rekan Anda langsung lewat kanal yang Anda kenal (telepon atau pesan internal) dan pastikan ia sendiri yang mengajukan permintaan ini. Jangan konfirmasi hanya karena menerima email ini.",
      ),
    ).toBeDefined();
    expect((await semuaPeranTuntas("heading", { level: 2 })).map((h) => h.textContent)).toEqual([
      "Menunggu jawaban Anda",
      "Sudah Anda konfirmasi",
      "Permintaan atas akun Anda",
    ]);
    const a = kartu(ID_A);
    expect(within(a).getByRole("heading", { level: 3 }).textContent).toBe("Budi Santoso");
    expect(a.textContent).toMatch(/WIB/);
    expect(a.textContent).toContain("Baru");
    expect(within(a).getByRole("button", { name: "Tolak" })).toBeDefined();
    expect(within(a).getByRole("button", { name: "Konfirmasi" }).hasAttribute("disabled")).toBe(false);
    expect(within(kartu(ID_B)).getByRole("heading", { level: 3 }).textContent).toBe("s***@contoh.id");
    const c = kartu(ID_C);
    expect(c.textContent).toContain("Disetujui (masa tunggu)");
    expect(within(c).getByRole("button", { name: "Batalkan permintaan" })).toBeDefined();
    expect(within(c).queryByRole("button", { name: "Konfirmasi" })).toBeNull();
    expect(screen.getByText(TEKS.bannerPemilik)).toBeDefined();
  });

  test("NEGATIF K-11: Konfirmasi nonaktif beralasan untuk Terverifikasi/Disetujui; Tolak tetap ada", async () => {
    halamanUji(klien({}, { ...KOSONG, awaiting_my_response: [rekan({ request_id: ID_A, status: "verified" }), rekan({ request_id: ID_B, status: "approved" })] }));
    for (const id of [ID_A, ID_B]) {
      await tuntas();
      const k = kartu(id);
      const konfirmasi = within(k).getByRole("button", { name: "Konfirmasi" });
      expect(konfirmasi.hasAttribute("disabled")).toBe(true);
      expect(within(k).getByText("Permintaan ini sudah terverifikasi")).toBeDefined();
      expect(konfirmasi.getAttribute("aria-describedby")).toContain(`alasan-konfirmasi-${id}`);
      expect(within(k).getByRole("button", { name: "Tolak" }).hasAttribute("disabled")).toBe(false);
    }
  });

  test("kosong: 'Tidak ada permintaan pemulihan rekan' dan 'Kembali ke Tim HR'", async () => {
    halamanUji(klien({}, KOSONG));
    expect(await teksTuntas("Tidak ada permintaan pemulihan rekan")).toBeDefined();
    expect(screen.getByRole("link", { name: "Kembali ke Tim HR" }).getAttribute("href")).toBe("/kelola-hr");
  });

  test("konfirmasi: panel bertanya dengan nama pemohon, fokus ke panel; Ya, konfirmasi → 200, pesan, daftar dimuat ulang", async () => {
    const k = klien();
    halamanUji(k);
    await tuntas();
    kartu(ID_A);
    const tombol = within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" });
    fireEvent.click(tombol);
    const panel = await peranTuntas("group", { name: "Konfirmasi bahwa Budi Santoso sendiri yang mengajukan permintaan ini?" });
    await waitFor(() => { expect(document.activeElement).toBe(panel); });
    expect(k.jawab).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, konfirmasi" }));
    expect(await teksTuntas("Jawaban Anda tercatat.")).toBeDefined();
    expect(k.jawab).toHaveBeenCalledExactlyOnceWith(ID_A, "confirm");
    await tuntas();
    expect(k.daftar).toHaveBeenCalledTimes(2);
  });

  test("tolak: panel menyebut dampak; Batal mengembalikan fokus ke pemicu tanpa API; Ya, tolak → jawab reject", async () => {
    const k = klien();
    halamanUji(k);
    await tuntas();
    kartu(ID_B);
    const tombol = within(kartu(ID_B)).getByRole("button", { name: "Tolak" });
    tombol.focus();
    fireEvent.click(tombol);
    const panel = await peranTuntas("group", { name: "Tolak permintaan ini?" });
    expect(panel.textContent).toContain("Satu penolakan menghentikan permintaan, dan Verifikator akan menyelidikinya.");
    fireEvent.click(within(panel).getByRole("button", { name: "Batal" }));
    await waitFor(() => { expect(document.activeElement).toBe(tombol); });
    expect(k.jawab).not.toHaveBeenCalled();
    fireEvent.click(tombol);
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, tolak" }));
    await teksTuntas("Jawaban Anda tercatat.");
    expect(k.jawab).toHaveBeenCalledExactlyOnceWith(ID_B, "reject");
  });

  test("sudah Anda konfirmasi: Batalkan permintaan → panel → batalkan tanpa login ulang", async () => {
    const k = klien();
    halamanUji(k);
    await tuntas();
    kartu(ID_C);
    fireEvent.click(within(kartu(ID_C)).getByRole("button", { name: "Batalkan permintaan" }));
    fireEvent.click(within(await peranTuntas("group", { name: TEKS.judulPanelBatal })).getByRole("button", { name: "Ya, batalkan" }));
    expect(await teksTuntas("Permintaan dibatalkan.")).toBeDefined();
    expect(k.batalkan).toHaveBeenCalledExactlyOnceWith(ID_C);
    expect(k.jawab).not.toHaveBeenCalled();
  });

  test.each([
    [409, RC.konflikStatus, "Permintaan ini sudah selesai atau sudah Anda jawab."],
    [404, RC.tidakDitemukan, "Data tidak ditemukan."],
    [409, RC.pemulihanPemisahanTugas, "Anda tidak dapat menjadi saksi untuk permintaan ini."],
    [403, RC.csrfDitolak, "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi."],
    [503, undefined, "Layanan sedang tidak tersedia. Coba lagi nanti."],
  ])("jawaban %i %s → pesan dari kode tanpa rincian, tanpa pengalihan", async (status, kode, pesan) => {
    const arahkan = vi.fn();
    const k = klien({ jawab: vi.fn(() => gagal(status, kode)) });
    halamanUji(k, { arahkan });
    await tuntas();
    kartu(ID_A);
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    const alert = await peranTuntas("alert");
    expect(alert.textContent).toContain(pesan);
    expect(alert.textContent).not.toMatch(/keanggotaan|7 hari|Pesan uji/);
    expect(arahkan).not.toHaveBeenCalled();
  });

  test("401 lain (sesi berakhir) saat menjawab → layar sesi berakhir dan pengalihan ke login biasa", async () => {
    const arahkan = vi.fn();
    halamanUji(klien({ jawab: vi.fn(() => gagal(401, RC.belumLogin)) }), { arahkan });
    await tuntas();
    kartu(ID_A);
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    await tuntas();
    expect(arahkan).toHaveBeenCalledWith("/auth/login");
  });

  test("403 (perusahaan belum Aktif) saat memuat → layar akses, bukan daftar", async () => {
    halamanUji(klien({ daftar: vi.fn(() => gagal(403)) }));
    expect(await teksTuntas("Perusahaan Anda belum aktif")).toBeDefined();
  });
});

// trace: rancangan A32-T15 K-03, K-04, §3.3 alur login ulang; review keamanan S-07, C-3; TD-247, TD-275
describe("HalamanPemulihan: login ulang dan niat (P7b)", () => {
  async function sampaiPanelMasukUlang(k: ReturnType<typeof klien>, arahkan = vi.fn()) {
    halamanUji(k, { arahkan });
    await tuntas();
    kartu(ID_A);
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    return peranTuntas("group", { name: "Masuk ulang" });
  }

  test("401 2008 → panel login ulang dengan teks bantuan; tanpa navigasi otomatis; sesi tidak dianggap berakhir", async () => {
    const arahkan = vi.fn();
    const k = klien({ jawab: vi.fn(() => gagal(401, RC.autentikasiUlang)) });
    const panel = await sampaiPanelMasukUlang(k, arahkan);
    expect(panel.textContent).toContain("Untuk keamanan, masuk ulang dengan password dan kode WhatsApp, lalu tekan tombol sekali lagi.");
    expect(panel.textContent).toContain(TEKS.bantuanMasukUlang);
    await waitFor(() => { expect(document.activeElement).toBe(panel); });
    expect(arahkan).not.toHaveBeenCalled();
    expect(screen.queryByText("Sesi berakhir")).toBeNull();
    expect(screen.queryByText("Jawaban Anda tercatat.")).toBeNull();
    expect(niatTersimpan()).toBeNull();
  });

  test("tombol 'Masuk ulang' menyimpan niat terikat hash subjek lalu membuka /auth/login?reauth=1&return_to=/kelola-hr/pemulihan-akses", async () => {
    const arahkan = vi.fn();
    const panel = await sampaiPanelMasukUlang(klien({ jawab: vi.fn(() => gagal(401, RC.autentikasiUlang)) }), arahkan);
    fireEvent.click(within(panel).getByRole("button", { name: "Masuk ulang" }));
    expect(arahkan).toHaveBeenCalledExactlyOnceWith("/auth/login?reauth=1&return_to=/kelola-hr/pemulihan-akses");
    expect(URL_MASUK_ULANG).toBe("/auth/login?reauth=1&return_to=/kelola-hr/pemulihan-akses");
    expect(JSON.parse(niatTersimpan() ?? "")).toEqual({ request_id: ID_A, response: "confirm", kedaluwarsa: jam() + UMUR_NIAT_MS, subjek: SUBJEK });
    // Niat tidak pernah masuk URL.
    expect(arahkan.mock.calls[0]?.[0]).not.toContain(ID_A);
  });

  test("sesudah kembali: niat sah membuka panel dengan pilihan terisi; POST hanya sesudah klik; niat dihapus", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k);
    const panel = await peranTuntas("group", { name: "Konfirmasi bahwa Budi Santoso sendiri yang mengajukan permintaan ini?" });
    expect(niatTersimpan()).toBeNull();
    await tuntas();
    expect(k.jawab).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, konfirmasi" }));
    await teksTuntas("Jawaban Anda tercatat.");
    expect(k.jawab).toHaveBeenCalledExactlyOnceWith(ID_A, "confirm");
  });

  // trace: TD-274 butir 1 (KEPUTUSAN-1085), NEGATIF: login ulang ditinggal di halaman kode lalu kembali dengan sesi lama
  // (subjek sama): niat hanya membuka panel, tidak dieksekusi; klik berikutnya tetap 2008 → panel "Masuk ulang" lagi
  test("negatif: login ulang ditinggal lalu kembali → niat tidak dieksekusi, klik tetap 2008 dan panel Masuk ulang lagi (TD-274)", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK }, T0);
    const arahkan = vi.fn();
    const k = klien({ jawab: vi.fn(() => gagal(401, RC.autentikasiUlang)) });
    halamanUji(k, { arahkan });
    const panel = await peranTuntas("group", { name: "Konfirmasi bahwa Budi Santoso sendiri yang mengajukan permintaan ini?" });
    await tuntas();
    expect(k.jawab).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, konfirmasi" }));
    expect(await peranTuntas("group", { name: "Masuk ulang" })).toBeDefined();
    expect(k.jawab).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("Jawaban Anda tercatat.")).toBeNull();
    expect(arahkan).not.toHaveBeenCalled();
    expect(niatTersimpan()).toBeNull();
  });

  test("niat tolak sah membuka panel tolak (juga untuk status Terverifikasi)", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_B, response: "reject", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k);
    expect(await peranTuntas("group", { name: "Tolak permintaan ini?" })).toBeDefined();
    expect(k.jawab).not.toHaveBeenCalled();
  });

  async function tanpaPanelTanpaPost(k: ReturnType<typeof klien>) {
    await tuntas();
    kartu(ID_A);
    await tuntas();
    expect(screen.queryByRole("group")).toBeNull();
    expect(k.jawab).not.toHaveBeenCalled();
    expect(k.batalkan).not.toHaveBeenCalled();
    expect(niatTersimpan()).toBeNull();
  }

  test("NEGATIF C-3: niat milik subjek lain → dibuang tanpa membuka panel dan tanpa POST", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK_LAIN }, T0);
    const k = klien();
    halamanUji(k);
    await tanpaPanelTanpaPost(k);
  });

  test("NEGATIF C-3: login ulang tanpa sesi aktif (subjek sesi baru berbeda) → niat dibuang, nol POST", async () => {
    // Niat dibuat oleh sesi subjek A; `reauth=1` tanpa sesi tidak membawa `reauth_sub`, dan yang masuk subjek B.
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "reject", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k, { subjek: SUBJEK_LAIN });
    await tanpaPanelTanpaPost(k);
  });

  test("NEGATIF: niat kedaluwarsa (5 menit + 1 detik, jam tiruan) → dibuang", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k, { sekarang: () => T0 + UMUR_NIAT_MS + 1_000 });
    await tanpaPanelTanpaPost(k);
  });

  test("NEGATIF: niat untuk permintaan yang tidak ada di daftar → dibuang", async () => {
    simpanNiat(window.sessionStorage, { request_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1aff", response: "confirm", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k);
    await tanpaPanelTanpaPost(k);
  });

  test("NEGATIF: niat konfirmasi untuk permintaan Terverifikasi, atau untuk permintaan yang sudah Anda konfirmasi → dibuang", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_B, response: "confirm", subjek: SUBJEK }, T0);
    const k = klien();
    halamanUji(k);
    await tanpaPanelTanpaPost(k);
    cleanup();
    simpanNiat(window.sessionStorage, { request_id: ID_C, response: "reject", subjek: SUBJEK }, T0);
    const k2 = klien();
    halamanUji(k2);
    await tanpaPanelTanpaPost(k2);
  });

  test("NEGATIF: niat di query (?jawab=...) diabaikan: tanpa panel, nol POST", async () => {
    window.history.replaceState(null, "", `${JALUR_PEMULIHAN}?jawab=${ID_A}:confirm&response=confirm&request_id=${ID_A}`);
    const k = klien();
    halamanUji(k);
    await tanpaPanelTanpaPost(k);
  });

  test("NEGATIF: niat dengan kunci tambahan (mis. penanda kirim otomatis) → dibuang", async () => {
    window.sessionStorage.setItem(
      KUNCI_NIAT,
      JSON.stringify({ request_id: ID_A, response: "confirm", kedaluwarsa: T0 + 60_000, subjek: SUBJEK, otomatis: true }),
    );
    const k = klien();
    halamanUji(k);
    await tanpaPanelTanpaPost(k);
  });

  test.each([
    ["200", () => ok(null), "Jawaban Anda tercatat."],
    ["3005", () => gagal(409, RC.konflikStatus), "Permintaan ini sudah selesai atau sudah Anda jawab."],
    ["404", () => gagal(404, RC.tidakDitemukan), "Data tidak ditemukan."],
  ])("niat dihapus sesudah %s", async (_n, jawab, pesan) => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK }, T0);
    const k = klien({ jawab: vi.fn(jawab) });
    halamanUji(k);
    const panel = await peranTuntas("group");
    window.sessionStorage.setItem(KUNCI_NIAT, "sisa"); // penanda: harus hilang sesudah jawaban
    fireEvent.click(within(panel).getByRole("button", { name: "Ya, konfirmasi" }));
    expect(await teksTuntas(pesan)).toBeDefined();
    expect(niatTersimpan()).toBeNull();
  });

  test("NEGATIF S-07 (klien sungguhan): 401 selain 2008 menghapus niat dan mengalihkan ke login biasa", async () => {
    window.sessionStorage.setItem(KUNCI_NIAT, "niat-lama");
    const arahkan = vi.fn();
    const fetchUji = vi.fn((masukan: RequestInfo | URL) => {
      const r = masukan as Request;
      const badan = r.method === "GET" ? amplop(DAFTAR) : amplopGalat(RC.belumLogin);
      return Promise.resolve(new Response(JSON.stringify(badan), { status: r.method === "GET" ? 200 : 401, headers: { "content-type": "application/json" } }));
    });
    const k = buatKlienPemulihan("t", { basis: "http://127.0.0.1/bff", fetch: fetchUji });
    // Pembacaan pertama sudah membuang niat lama; niat baru ditanam sebelum aksi.
    halamanUji(k, { arahkan });
    await tuntas();
    kartu(ID_A);
    window.sessionStorage.setItem(KUNCI_NIAT, "niat-lain");
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    await tuntas();
    expect(arahkan).toHaveBeenCalledWith("/auth/login");
    expect(niatTersimpan()).toBeNull();
  });

  test("NEGATIF S-07 (klien sungguhan): 401 2008 TIDAK menghapus niat dan tidak mengalihkan", async () => {
    const arahkan = vi.fn();
    const fetchUji = vi.fn((masukan: RequestInfo | URL) => {
      const r = masukan as Request;
      const badan = r.method === "GET" ? amplop(DAFTAR) : amplopGalat(RC.autentikasiUlang);
      return Promise.resolve(new Response(JSON.stringify(badan), { status: r.method === "GET" ? 200 : 401, headers: { "content-type": "application/json" } }));
    });
    halamanUji(buatKlienPemulihan("t", { basis: "http://127.0.0.1/bff", fetch: fetchUji }), { arahkan });
    await tuntas();
    kartu(ID_A);
    window.sessionStorage.setItem(KUNCI_NIAT, "penanda");
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    expect(await peranTuntas("group", { name: "Masuk ulang" })).toBeDefined();
    expect(niatTersimpan()).toBe("penanda");
    expect(arahkan).not.toHaveBeenCalled();
  });

  test("keluar menghapus niat (S-07)", () => {
    window.sessionStorage.setItem(KUNCI_NIAT, "niat");
    render(
      <KerangkaKorporat csrfToken="t" klienPemulihan={klien({}, KOSONG)}>
        <p>isi</p>
      </KerangkaKorporat>,
    );
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    if (form === null) throw new Error("form keluar");
    form.addEventListener("submit", (e) => {
      e.preventDefault();
    });
    fireEvent.submit(form);
    expect(niatTersimpan()).toBeNull();
  });
});

// trace: review kode A32-T15 P7 C-2 dan review keamanan P7 N-1, KEPUTUSAN-1083
describe("catatan review P7: daftar hanya confirmed_by_me, muat gagal, 401 di layar akses", () => {
  test("hanya ada permintaan yang sudah Anda konfirmasi: bagian itu tampil, bukan keadaan kosong", async () => {
    halamanUji(klien({}, { ...KOSONG, confirmed_by_me: [rekan({ request_id: ID_C, status: "approved" })] }));
    await tuntas();
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["Sudah Anda konfirmasi"]);
    expect(screen.queryByText("Tidak ada permintaan pemulihan rekan")).toBeNull();
    expect(screen.queryByRole("link", { name: "Kembali ke Tim HR" })).toBeNull();
    expect(within(kartu(ID_C)).getByRole("button", { name: "Batalkan permintaan" })).toBeDefined();
  });

  test("NEGATIF: memuat daftar gagal (503) → niat dihapus tanpa panel dan tanpa POST", async () => {
    simpanNiat(window.sessionStorage, { request_id: ID_A, response: "confirm", subjek: SUBJEK }, T0);
    const k = klien({ daftar: vi.fn(() => gagal(503)) });
    halamanUji(k);
    await tuntas();
    expect(screen.getByText("Daftar permintaan tidak dapat dimuat")).toBeDefined();
    expect(screen.queryByRole("group")).toBeNull();
    expect(k.jawab).not.toHaveBeenCalled();
    expect(niatTersimpan()).toBeNull();
  });

  test.each([
    ["2001 sesi berakhir", RC.belumLogin],
    ["2004 akun nonaktif", RC.akunNonaktif],
    ["2007 aktivasi diproses", RC.aktivasiDiproses],
  ])("N-1: layar akses untuk 401 %s menghapus niat (klien lain, mis. Tim HR)", async (_n, kode) => {
    window.sessionStorage.setItem(KUNCI_NIAT, "niat");
    render(<GalatAkses galat={galatHr(401, amplopGalat(kode))} arahkan={vi.fn()} muatUlang={vi.fn()} />);
    await tuntas();
    expect(niatTersimpan()).toBeNull();
  });

  test("N-1: layar akses 403 (perusahaan belum Aktif) tidak menghapus niat", async () => {
    window.sessionStorage.setItem(KUNCI_NIAT, "niat");
    render(<GalatAkses galat={galatHr(403, {})} />);
    await tuntas();
    expect(niatTersimpan()).toBe("niat");
  });
});

describe("kerangka, Tim HR, rute, dan aksesibilitas", () => {
  test("banner tampil di kerangka member area (di atas isi <main>); Tim HR tetap menu aktif di halaman rekan", async () => {
    render(
      <KerangkaKorporat csrfToken="t" klienPemulihan={klien()}>
        <p>isi halaman</p>
      </KerangkaKorporat>,
    );
    const main = screen.getByRole("main");
    const banner = await teksTuntas(TEKS.bannerPemilik);
    const isi = within(main).getByText("isi halaman");
    expect(banner.compareDocumentPosition(isi) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    cleanup();
    jalur.nilai = JALUR_PEMULIHAN;
    render(
      <KerangkaKorporat csrfToken="t" klienPemulihan={klien()}>
        <p>isi</p>
      </KerangkaKorporat>,
    );
    // Jejak halaman di kepala juga menaut ke Tim HR; menu aktif diperiksa di navigasi Menu.
    const menu = screen.getByRole("navigation", { name: "Menu" });
    expect(within(menu).getByRole("link", { name: "Tim HR" }).getAttribute("aria-current")).toBe("page");
    expect(menu.children).toHaveLength(6); // lima menu CR-039 + Profil perusahaan (CR-054)
  });

  test("Tim HR: tautan sekunder ke halaman rekan hanya bila ada permintaan (termasuk yang sudah Anda konfirmasi)", async () => {
    const hr = { daftar: () => Promise.resolve({ ok: true as const, data: [] }), nonaktifkan: () => Promise.resolve(galatHr(500, {})), undang: () => Promise.resolve(galatHr(500, {})), ubahPeran: () => Promise.resolve(galatHr(500, {})) };
    const k = klien({}, { ...KOSONG, confirmed_by_me: [rekan({ request_id: ID_C, status: "approved" })] });
    render(<KelolaHr csrfToken="t" klien={hr} klienPemulihan={k} />);
    expect((await peranTuntas("link", { name: "Permintaan pemulihan rekan" })).getAttribute("href")).toBe(JALUR_PEMULIHAN);
    cleanup();
    const kosong = klien({}, KOSONG);
    render(<KelolaHr csrfToken="t" klien={hr} klienPemulihan={kosong} />);
    await tuntas();
    expect(kosong.daftar).toHaveBeenCalled();
    expect(screen.queryByRole("link", { name: "Permintaan pemulihan rekan" })).toBeNull();
  });

  test("rute /kelola-hr/pemulihan-akses mengekspor halaman server dengan judul", () => {
    expect(typeof halaman.default).toBe("function");
    expect(halaman.metadata.title).toBe("Permintaan pemulihan rekan");
  });

  test("aksesibilitas: halaman dengan kartu dan panel terbuka, banner dalam kerangka", async () => {
    const { container, unmount } = halamanUji(klien());
    await tuntas();
    kartu(ID_A);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    await peranTuntas("group");
    expect(await pelanggaranA11y(container)).toEqual([]);
    unmount();
    const k = klien({ jawab: vi.fn(() => gagal(401, RC.autentikasiUlang)) });
    const h = halamanUji(k);
    await tuntas();
    kartu(ID_A);
    fireEvent.click(within(kartu(ID_A)).getByRole("button", { name: "Konfirmasi" }));
    fireEvent.click(within(await peranTuntas("group")).getByRole("button", { name: "Ya, konfirmasi" }));
    await peranTuntas("group", { name: "Masuk ulang" });
    expect(await pelanggaranA11y(h.container)).toEqual([]);
    h.unmount();
    const kerangka = render(
      <KerangkaKorporat csrfToken="t" klienPemulihan={klien()}>
        <h1>Beranda</h1>
      </KerangkaKorporat>,
    );
    await teksTuntas(TEKS.bannerPemilik);
    fireEvent.click(screen.getByRole("button", { name: "Batalkan permintaan" }));
    await peranTuntas("group");
    expect(await pelanggaranA11y(kerangka.container)).toEqual([]);
  });
});
