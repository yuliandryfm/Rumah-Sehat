import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { KlienCms } from "../../lib/cms/klien.ts";
import { galat } from "../../lib/cms/klien.ts";
import type { Konten } from "../../lib/cms/model.ts";
import { DaftarKonten } from "./DaftarKonten.tsx";
import { EditorKonten } from "./EditorKonten.tsx";
import { PratinjauAman } from "./PratinjauAman.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

const router = vi.hoisted(() => ({ replace: vi.fn() }));
vi.mock("next/navigation", () => ({ usePathname: () => "/konten", useRouter: () => router }));

afterEach(() => {
  cleanup();
  router.replace.mockReset();
});

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const konten = (o: Partial<Konten> = {}): Konten => ({
  content_id: ID,
  title: "Tentang Kami",
  content_type: "info_page",
  channel: "site",
  site_page: "about",
  display_status: "draft",
  editorial_status: "draft",
  body: "## Siapa kami",
  created_at: "2027-01-01T00:00:00Z",
  updated_at: "2027-01-01T00:00:00Z",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, body: unknown = {}) => Promise.resolve(galat(status, body));

function klienUji(o: Partial<KlienCms> = {}): KlienCms {
  const tak = () => Promise.reject(new Error("tidak diharapkan dipanggil"));
  return {
    daftar: () => ok({ items: [], hasMore: false, nextCursor: null }),
    ambil: () => ok(konten()),
    buat: tak,
    ubah: tak,
    jadwalkan: tak,
    arsipkan: tak,
    hapus: tak,
    pulihkan: tak,
    unggahGambar: tak,
    ...o,
  };
}

const siap = () =>
  waitFor(() => {
    expect(screen.getByLabelText<HTMLInputElement>("Judul").value).toBe("Tentang Kami");
  });

describe("PratinjauAman (e2e jsdom: payload XSS)", () => {
  const PAYLOAD = '<script>window.__xss=1</script><img src=x onerror="window.__xss=1">[a](javascript:window.__xss=1)';

  test("iframe sandbox tanpa allow-same-origin dan tanpa allow-scripts; payload hanya teks di srcdoc", async () => {
    render(<PratinjauAman judul={PAYLOAD} markdown={PAYLOAD} />);
    const f = screen.getByTitle("Pratinjau konten");
    // Markup isi dibuat di microtask sesudah efek (TD-662: createRoot + flushSync, bukan react-dom/server).
    await waitFor(() => {
      expect(f.getAttribute("srcdoc")).toContain("situs-md");
    });
    expect(f.tagName).toBe("IFRAME");
    expect(f.hasAttribute("sandbox")).toBe(true);
    const sb = f.getAttribute("sandbox") ?? "";
    expect(sb).not.toContain("allow-same-origin");
    expect(sb).not.toContain("allow-scripts");
    expect(f.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(f.hasAttribute("src")).toBe(false);

    // Parse srcdoc seperti browser: tidak boleh ada elemen berbahaya dari payload.
    const doc = new DOMParser().parseFromString(f.getAttribute("srcdoc") ?? "", "text/html");
    expect(doc.querySelectorAll("script, img, iframe, a, object, embed").length).toBe(0);
    // Renderer situs (US-1802 AC7): HTML mentah tampil sebagai teks, tidak pernah menjadi elemen.
    expect(doc.querySelector(".situs-md")?.textContent.trim()).toBe(PAYLOAD);
    expect(doc.querySelector("h1")?.textContent).toBe(PAYLOAD);
    expect((window as unknown as { __xss?: number }).__xss).toBeUndefined();
    // TD-662: gaya situs dari stylesheet same-origin; tidak ada <style> inline (diblokir CSP yang diwarisi srcdoc).
    expect(doc.querySelector('link[rel="stylesheet"]')?.getAttribute("href")).toBe("/pratinjau-situs.css");
    expect(doc.querySelectorAll("style, [style]").length).toBe(0);
  });
});

describe("DaftarKonten", () => {
  test("403 menampilkan layar Tidak ada akses", async () => {
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeDefined();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("daftar kosong: Tidak ada konten", async () => {
    render(<DaftarKonten csrfToken="c" klien={klienUji()} />);
    expect(await screen.findByText("Tidak ada konten")).toBeDefined();
  });

  test("baris menampilkan kanal, halaman situs, status; judul berisi HTML tampil sebagai teks", async () => {
    const jahat = '<img src=x onerror=alert(1)>';
    render(
      <DaftarKonten
        csrfToken="c"
        klien={klienUji({ daftar: () => ok({ items: [konten({ title: jahat, display_status: "scheduled" })], hasMore: false, nextCursor: null }) })}
      />,
    );
    const baris = await screen.findByRole("row", { name: /img/ });
    expect(within(baris).getByText(jahat)).toBeDefined();
    expect(baris.querySelector("img")).toBeNull();
    // Kanal dan halaman situs di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(within(baris).getAllByText("Situs")).toHaveLength(2);
    expect(within(baris).getAllByText("Tentang Kami")).toHaveLength(2);
    expect(within(baris).getByText("Tayang (terjadwal)")).toBeDefined();
  });

  // trace: TD-1542 (daftar konten di ponsel 390 px: Judul, Status, dan aksi tetap; aksi satu baris penuh di bawah)
  test("ponsel: daftar aktif varian aksi-bawah dengan jenis, kanal, halaman, dan tayang sejak berlabel; Terhapus varian dasar", async () => {
    const daftar = vi.fn((s: Parameters<KlienCms["daftar"]>[0]) =>
      s.status === "deleted"
        ? ok({ items: [konten({ display_status: "deleted", deleted_at: "2027-01-02T00:00:00Z", delete_reason: "konten usang" })], hasMore: false, nextCursor: null })
        : ok({ items: [konten()], hasMore: false, nextCursor: null }),
    );
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar })} />);
    await screen.findByRole("button", { name: "Hapus" });
    periksaTabelRingkas(screen.getByRole("table", { name: "Daftar konten" }), {
      tetap: ["Judul", "Status", "Aksi"],
      sembunyi: ["Jenis", "Kanal", "Halaman situs", "Tayang sejak"],
      label: ["Jenis", "Kanal", "Halaman situs", "Tayang sejak"],
      aksiBawah: true,
    });
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "deleted" } });
    await screen.findByRole("button", { name: "Pulihkan" });
    periksaTabelRingkas(screen.getByRole("table", { name: "Daftar konten" }), {
      tetap: ["Judul", "Aksi"],
      sembunyi: ["Dihapus", "Alasan"],
      label: ["Dihapus", "Alasan"],
    });
  });

  test("saringan diteruskan ke API", async () => {
    const daftar = vi.fn(() => ok({ items: [], hasMore: false, nextCursor: null }));
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar })} />);
    await screen.findByText("Tidak ada konten");
    fireEvent.change(screen.getByLabelText("Kanal"), { target: { value: "site" } });
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "deleted" } });
    await waitFor(() => { expect(daftar).toHaveBeenLastCalledWith({ status: "deleted", channel: "site" }); });
  });

  // trace: TD-2506 (filter terlipat di ponsel; CSS media query dibuktikan E2E DN-8)
  test("ponsel: tombol Filter melipat keempat filter dan meringkas filter yang aktif", async () => {
    const daftar = vi.fn(() => ok({ items: [], hasMore: false, nextCursor: null }));
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar })} />);
    await screen.findByText("Tidak ada konten");
    const tombol = screen.getByRole("button", { name: /^Filter/ });
    const grup = screen.getByRole("group", { name: "Saring konten" });
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(tombol.getAttribute("aria-controls")).toBe(grup.id);
    expect(grup.hasAttribute("data-terbuka")).toBe(false);
    expect(tombol.textContent).toContain("Semua konten");
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("true");
    expect(grup.hasAttribute("data-terbuka")).toBe(true);
    fireEvent.change(within(grup).getByLabelText("Kanal"), { target: { value: "site" } });
    fireEvent.change(within(grup).getByLabelText("Status"), { target: { value: "deleted" } });
    expect(tombol.textContent).toContain("Kanal: Situs · Status: Terhapus");
    fireEvent.click(tombol);
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    expect(tombol.textContent).toContain("Status: Terhapus");
  });

  test("hapus: alasan wajib (kosong ditolak tanpa memanggil API), lalu terkirim dengan alasan", async () => {
    const hapus = vi.fn(() => ok({ content_id: ID }));
    render(
      <DaftarKonten csrfToken="c" klien={klienUji({ hapus, daftar: () => ok({ items: [konten()], hasMore: false, nextCursor: null }) })} />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Hapus" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    expect(within(dialog).getByText(/Alasan wajib diisi/)).toBeDefined();
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "  konten usang " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    await waitFor(() => { expect(hapus).toHaveBeenCalledWith(ID, "konten usang"); });
    expect(await screen.findByText(/dapat dipulihkan/)).toBeDefined();
  });

  test("filter Terhapus: kolom alasan dan tombol Pulihkan", async () => {
    const pulihkan = vi.fn(() => ok(konten()));
    const daftar = vi.fn(() =>
      ok({ items: [konten({ display_status: "deleted", deleted_at: "2027-01-02T00:00:00Z", delete_reason: "konten usang" })], hasMore: false, nextCursor: null }),
    );
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar, pulihkan })} />);
    fireEvent.change(await screen.findByLabelText("Status"), { target: { value: "deleted" } });
    expect(await screen.findAllByText("konten usang")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Pulihkan" }));
    await waitFor(() => { expect(pulihkan).toHaveBeenCalledWith(ID); });
    expect(await screen.findByText("Konten dipulihkan dengan status Draf.")).toBeDefined();
  });

  // trace: US-1101 AC3
  test("pulihkan konten yang tadinya tayang: pesan menyebut konten kembali tayang", async () => {
    const pulihkan = vi.fn(() => ok(konten({ display_status: "live" })));
    const daftar = vi.fn(() =>
      ok({ items: [konten({ display_status: "deleted", deleted_at: "2027-01-02T00:00:00Z", delete_reason: "salah unggah" })], hasMore: false, nextCursor: null }),
    );
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar, pulihkan })} />);
    fireEvent.change(await screen.findByLabelText("Status"), { target: { value: "deleted" } });
    fireEvent.click(await screen.findByRole("button", { name: "Pulihkan" }));
    expect(await screen.findByText("Konten dipulihkan dan kembali tayang di kanalnya.")).toBeDefined();
  });
});

describe("EditorKonten", () => {
  test("konten baru: simpan memanggil buat lalu pindah ke editor; judul kosong ditolak", async () => {
    const buat = vi.fn(() => ok(konten()));
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat })} />);
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    expect(await screen.findByText("Judul wajib diisi (1-200 karakter).")).toBeDefined();
    expect(buat).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Judul"), { target: { value: "Tentang Kami" } });
    fireEvent.change(screen.getByLabelText("Isi (Markdown)"), { target: { value: "## Siapa kami" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => { expect(router.replace).toHaveBeenCalledWith(`/konten/${ID}`); });
    expect(buat).toHaveBeenCalledWith(expect.objectContaining({ title: "Tentang Kami", channel: "site", site_page: "about", body: "## Siapa kami" }));
  });

  test("pratinjau mengikuti isi yang diketik dan tetap sandbox", async () => {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji()} />);
    await siap();
    fireEvent.change(screen.getByLabelText("Isi (Markdown)"), { target: { value: "<script>alert(1)</script>" } });
    const f = screen.getByTitle("Pratinjau konten");
    await waitFor(() => {
      expect(f.getAttribute("srcdoc")).toContain("&lt;script&gt;alert(1)&lt;/script&gt;");
    });
    expect(f.getAttribute("sandbox")).toBe("");
  });

  test("galat per baris dari API ditampilkan sebagai teks, bukan HTML", async () => {
    const pesan = 'HTML mentah tidak diizinkan: <script>alert(1)</script>';
    const ubah = vi.fn(() => gagal(422, amplopGalat(RC.dataTidakValid, [{ field: "body", code: "raw_html", message: pesan }])));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ubah })} />);
    await siap();
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    const teks = await screen.findByText(pesan);
    expect(teks.querySelector("script")).toBeNull();
    expect(document.querySelector(".rs-field__error script")).toBeNull();
  });

  test("tayangkan: dialog konfirmasi menyebut versi lama berakhir; menyimpan lalu menjadwalkan", async () => {
    const ubah = vi.fn(() => ok(konten()));
    const jadwalkan = vi.fn(() => ok(konten({ display_status: "live", editorial_status: "scheduled" })));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ubah, jadwalkan })} />);
    await siap();
    fireEvent.click(screen.getByRole("button", { name: "Tayangkan" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText(/berakhir dan digantikan/)).toBeDefined();
    fireEvent.click(within(dialog).getByRole("button", { name: "Tayangkan" }));
    await waitFor(() => { expect(jadwalkan).toHaveBeenCalledWith(ID, null, null); });
    expect(ubah).toHaveBeenCalledOnce();
    expect(await screen.findByText("Konten ditayangkan.")).toBeDefined();
  });

  test("jadwal: waktu lokal dikirim sebagai ISO dengan offset WIB", async () => {
    const jadwalkan = vi.fn(() => ok(konten({ display_status: "scheduled" })));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ubah: () => ok(konten()), jadwalkan })} />);
    await siap();
    fireEvent.change(screen.getByLabelText("Mulai tayang"), { target: { value: "2027-03-01T08:00" } });
    fireEvent.click(screen.getByRole("button", { name: "Jadwalkan" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Jadwalkan" }));
    await waitFor(() => { expect(jadwalkan).toHaveBeenCalledWith(ID, "2027-03-01T08:00:00+07:00", null); });
  });

  test("arsipkan memanggil API", async () => {
    const arsipkan = vi.fn(() => ok(konten({ display_status: "archived", editorial_status: "archived" })));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ arsipkan })} />);
    await siap();
    fireEvent.click(screen.getByRole("button", { name: "Arsipkan" }));
    await waitFor(() => { expect(arsipkan).toHaveBeenCalledWith(ID); });
    expect(await screen.findByText(/diarsipkan/)).toBeDefined();
  });

  test("hapus dari editor: alasan wajib lalu kembali ke daftar", async () => {
    const hapus = vi.fn(() => ok({ content_id: ID }));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ hapus })} />);
    await siap();
    fireEvent.click(screen.getByRole("button", { name: "Hapus" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    expect(hapus).not.toHaveBeenCalled();
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "usang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    await waitFor(() => { expect(router.replace).toHaveBeenCalledWith("/konten"); });
    expect(hapus).toHaveBeenCalledWith(ID, "usang");
  });

  test("gambar: teks alternatif wajib sebelum unggah (API tidak dipanggil)", async () => {
    const unggahGambar = vi.fn(() => ok(konten()));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ unggahGambar })} />);
    await siap();
    const berkas = new File([new Uint8Array(3)], "a.png", { type: "image/png" });
    fireEvent.change(screen.getByLabelText(/Berkas gambar/), { target: { files: [berkas] } });
    fireEvent.click(screen.getByRole("button", { name: "Unggah dan pasang gambar" }));
    expect(await screen.findByText(/Teks alternatif wajib diisi/)).toBeDefined();
    expect(unggahGambar).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Teks alternatif gambar"), { target: { value: "Ilustrasi dokter" } });
    fireEvent.click(screen.getByRole("button", { name: "Unggah dan pasang gambar" }));
    await waitFor(() => { expect(unggahGambar).toHaveBeenCalledWith(ID, berkas, "Ilustrasi dokter"); });
  });

  test("konten tayang tidak dapat diubah: isian terkunci, tanpa Simpan/Tayangkan", async () => {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => ok(konten({ display_status: "live" })) })} />);
    expect(await screen.findByText("Konten tidak dapat diubah")).toBeDefined();
    expect(screen.getByLabelText<HTMLInputElement>("Judul").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Simpan draf" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tayangkan" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Arsipkan" })).toBeNull();
  });

  test("403 pada muat: Tidak ada akses; 404: Konten tidak ditemukan", async () => {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeDefined();
    cleanup();
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => gagal(404) })} />);
    expect(await screen.findByText("Konten tidak ditemukan")).toBeDefined();
  });

  test("kanal Aplikasi menyembunyikan halaman situs dan mengirim site_page null", async () => {
    const buat = vi.fn(() => ok(konten()));
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat })} />);
    expect(screen.getByLabelText("Halaman situs tujuan")).toBeDefined();
    fireEvent.change(screen.getByLabelText("Kanal"), { target: { value: "app" } });
    expect(screen.queryByLabelText("Halaman situs tujuan")).toBeNull();
    fireEvent.change(screen.getByLabelText("Judul"), { target: { value: "Banner" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => { expect(buat).toHaveBeenCalledWith(expect.objectContaining({ channel: "app", site_page: null })); });
  });

  // trace: TD-668 Q2 (CR-058)
  test("jenis Promo kanal situs menyembunyikan halaman situs dan mengirim site_page null; jenis lain tetap memilih halaman", async () => {
    const buat = vi.fn(() => ok(konten()));
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat })} />);
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "promo" } });
    expect(screen.queryByLabelText("Halaman situs tujuan")).toBeNull();
    expect(screen.getByText("Promo kanal situs tampil di bagian Promo Beranda (tiga terbaru) dan di halaman Promo situs.")).toBeDefined();
    fireEvent.change(screen.getByLabelText("Kanal"), { target: { value: "app_and_site" } });
    expect(screen.queryByLabelText("Halaman situs tujuan")).toBeNull();
    fireEvent.change(screen.getByLabelText("Judul"), { target: { value: "Promo sintetis" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => {
      expect(buat).toHaveBeenCalledWith(expect.objectContaining({ content_type: "promo", channel: "app_and_site", site_page: null }));
    });
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "article" } });
    expect(screen.getByLabelText("Halaman situs tujuan")).toBeDefined();
    expect(screen.queryByText(/Promo kanal situs tampil/)).toBeNull();
  });

  test("promo lama yang masih menyimpan halaman situs disimpan ulang tanpa halaman; tautan tidak tampil di form", async () => {
    const promoLama = konten({ content_type: "promo", title: "Tentang Kami", site_page: "home", link_target_type: null, link_target_ref: null });
    const ubah = vi.fn(() => ok(promoLama));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => ok(promoLama), ubah })} />);
    await siap();
    expect(screen.queryByLabelText("Halaman situs tujuan")).toBeNull();
    expect(screen.queryByLabelText(/tautan/i)).toBeNull();
    expect(screen.getByText(/tampil di situs sebagai "Berlaku sampai"/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => {
      expect(ubah).toHaveBeenCalledWith(ID, expect.objectContaining({ content_type: "promo", site_page: null }));
    });
  });

  // trace: US-1101 AC1
  test("kategori: hanya untuk Artikel dan Promo, dikirim tanpa spasi tepi; kosong = null", async () => {
    const buat = vi.fn(() => ok(konten()));
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat })} />);
    // Bawaan Halaman info: tanpa isian kategori.
    expect(screen.queryByLabelText("Kategori (opsional)")).toBeNull();
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "banner" } });
    expect(screen.queryByLabelText("Kategori (opsional)")).toBeNull();
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "article" } });
    const isian = screen.getByLabelText<HTMLInputElement>("Kategori (opsional)");
    expect(isian.maxLength).toBe(100);
    fireEvent.change(isian, { target: { value: "  Gizi keluarga  " } });
    fireEvent.change(screen.getByLabelText("Judul"), { target: { value: "Artikel sintetis" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => {
      expect(buat).toHaveBeenCalledWith(expect.objectContaining({ content_type: "article", category: "Gizi keluarga" }));
    });
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "promo" } });
    fireEvent.change(screen.getByLabelText("Kategori (opsional)"), { target: { value: "   " } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => {
      expect(buat).toHaveBeenLastCalledWith(expect.objectContaining({ content_type: "promo", category: null }));
    });
  });

  // trace: US-1101 AC1
  test("kategori tersimpan dimuat ke isian; galat kategori dari API tampil di bawah isian, bukan di daftar galat lain", async () => {
    const artikel = konten({ content_type: "article", site_page: "articles", category: "Kesehatan mental" });
    const ubah = vi.fn(() =>
      gagal(422, amplopGalat(RC.dataTidakValid, [{ field: "category", code: "too_long", message: "Maksimal 100 karakter" }])),
    );
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => ok(artikel), ubah })} />);
    await siap();
    expect(screen.getByLabelText<HTMLInputElement>("Kategori (opsional)").value).toBe("Kesehatan mental");
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => { expect(ubah).toHaveBeenCalledWith(ID, expect.objectContaining({ category: "Kesehatan mental" })); });
    expect(await screen.findByText("Maksimal 100 karakter")).toBeDefined();
    expect(screen.getByLabelText("Kategori (opsional)").getAttribute("aria-invalid")).toBe("true");
    expect(screen.queryByRole("list", { name: "Galat isian lain" })).toBeNull();
  });

  test("halaman info yang menyimpan kategori lama: isian tidak tampil, nilai lama dikirim ulang apa adanya", async () => {
    const ubah = vi.fn(() => ok(konten({ category: "Lama" })));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => ok(konten({ category: "Lama" })), ubah })} />);
    await siap();
    expect(screen.queryByLabelText("Kategori (opsional)")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => { expect(ubah).toHaveBeenCalledWith(ID, expect.objectContaining({ category: "Lama" })); });
  });

  // trace: US-1101 AC1
  test("gambar terpasang: keterangan berisi teks alternatif, tanpa ID berkas", async () => {
    const FILE = "0193a1b2-c3d4-7e5f-8a6b-000000000abc";
    render(
      <EditorKonten
        csrfToken="c"
        kontenId={ID}
        klien={klienUji({ ambil: () => ok(konten({ image_file_id: FILE, image_alt_text: "Ilustrasi dokter" })) })}
      />,
    );
    await siap();
    const ket = screen.getByText("Gambar terpasang").closest("p");
    expect(ket?.textContent).toContain('teks alternatif "Ilustrasi dokter"');
    expect(ket?.textContent).toContain("setelah konten tayang");
    expect(document.body.textContent).not.toContain(FILE);
  });
});

// trace: bo35 (galat server hapus konten disimpan sebagai objek dan tampil di dalam dialog lewat PesanGalat; 401 = "Masuk lagi")
describe("DialogAlasan hapus konten: galat server lewat PesanGalat (bo35)", () => {
  const KASUS = [
    [401, RC.belumLogin, true],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
  ] as const;
  const galatHapus = (status: number, kode: string | null) => () => gagal(status, kode === null ? {} : amplopGalat(kode));
  const ALASAN_PANJANG = [{ field: "delete_reason", code: "too_long", message: "Alasan paling banyak 500 karakter" }];

  async function kirimDariDaftar(hapus: KlienCms["hapus"]) {
    render(<DaftarKonten csrfToken="c" klien={klienUji({ hapus, daftar: () => ok({ items: [konten()], hasMore: false, nextCursor: null }) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Hapus" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "konten usang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    return dialog;
  }

  async function kirimDariEditor(hapus: KlienCms["hapus"]) {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ hapus })} />);
    await siap();
    fireEvent.click(screen.getByRole("button", { name: "Hapus" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "usang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    return dialog;
  }

  test.each(KASUS)("daftar: hapus gagal %s tampil di dialog (alasan tetap); tautan Masuk lagi = %s", async (status, kode, ada) => {
    const dialog = await kirimDariDaftar(galatHapus(status, kode));
    const alert = (await within(dialog).findByText("Konten belum dihapus")).closest<HTMLElement>("[role='alert']") ?? dialog;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    if (ada) {
      expect(within(alert).getByRole("link", { name: "Masuk lagi" }).getAttribute("href")).toContain("/auth/login?return_to=");
      expect(alert.textContent).toContain("Sesi Anda berakhir");
    }
    // Negatif: 403 hapus tidak mengganti seluruh layar dengan Tidak ada akses, dan alasan yang ditulis tidak hilang.
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
    expect(within(dialog).getByLabelText<HTMLTextAreaElement>("Alasan (wajib)").value).toBe("konten usang");
    expect(screen.queryByText("Tindakan gagal")).toBeNull();
  });

  test.each(KASUS)("editor: hapus gagal %s tampil di dialog, tidak pindah halaman; tautan Masuk lagi = %s", async (status, kode, ada) => {
    const dialog = await kirimDariEditor(galatHapus(status, kode));
    const alert = (await within(dialog).findByText("Konten belum dihapus")).closest<HTMLElement>("[role='alert']") ?? dialog;
    expect(within(alert).queryByRole("link", { name: "Masuk lagi" }) !== null).toBe(ada);
    expect(router.replace).not.toHaveBeenCalled();
    expect(within(dialog).getByLabelText<HTMLTextAreaElement>("Alasan (wajib)").value).toBe("usang");
  });

  test("daftar: 422 delete_reason tampil di bawah isian alasan, bukan Alert; diubah = hilang; 422 tanpa isian = galat server", async () => {
    const hapus = vi
      .fn<KlienCms["hapus"]>()
      .mockImplementationOnce(() => gagal(422, amplopGalat(RC.dataTidakValid, ALASAN_PANJANG)))
      .mockImplementationOnce(() => gagal(422, amplopGalat(RC.dataTidakValid)));
    const dialog = await kirimDariDaftar(hapus);
    const isian = within(dialog).getByLabelText("Alasan (wajib)");
    expect(await within(dialog).findByText("Alasan paling banyak 500 karakter")).toBeTruthy();
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    expect(document.getElementById(isian.getAttribute("aria-describedby") ?? "")?.textContent).toContain("Alasan paling banyak 500 karakter");
    expect(within(dialog).queryByText("Konten belum dihapus")).toBeNull();
    expect(within(dialog).queryByRole("link", { name: "Masuk lagi" })).toBeNull();
    fireEvent.change(isian, { target: { value: "konten usang lagi" } });
    expect(within(dialog).queryByText("Alasan paling banyak 500 karakter")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    expect(await within(dialog).findByText("Konten belum dihapus")).toBeTruthy();
    expect(within(dialog).queryByText("Alasan paling banyak 500 karakter")).toBeNull();
  });

  test("daftar: galat hapus konten A tidak terbawa ke dialog konten B", async () => {
    const daftar = vi.fn<KlienCms["daftar"]>(() =>
      ok({ items: [konten(), konten({ content_id: "01a2cbf8-a600-7000-8000-0000000000b2", title: "Kebijakan Privasi" })], hasMore: false, nextCursor: null }),
    );
    render(<DaftarKonten csrfToken="c" klien={klienUji({ hapus: () => gagal(500, {}), daftar })} />);
    const tombolHapus = await screen.findAllByRole("button", { name: "Hapus" });
    expect(tombolHapus).toHaveLength(2);
    const [hapusA, hapusB] = tombolHapus as [HTMLElement, HTMLElement];
    fireEvent.click(hapusA);
    let dialog = screen.getByRole("alertdialog");
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "konten usang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    expect(await within(dialog).findByText("Konten belum dihapus")).toBeTruthy();
    fireEvent.click(hapusB);
    dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByRole("heading").textContent).toContain("Kebijakan Privasi");
    expect(within(dialog).queryByText("Konten belum dihapus")).toBeNull();
    expect(within(dialog).getByLabelText<HTMLTextAreaElement>("Alasan (wajib)").value).toBe("");
  });

  test.each([404, 409])("daftar: hapus gagal %s memuat ulang daftar; judul dialog tetap walau barisnya hilang", async (status) => {
    const daftar = vi
      .fn<KlienCms["daftar"]>()
      .mockImplementationOnce(() => ok({ items: [konten()], hasMore: false, nextCursor: null }))
      .mockImplementation(() => ok({ items: [], hasMore: false, nextCursor: null }));
    render(<DaftarKonten csrfToken="c" klien={klienUji({ hapus: () => gagal(status, {}), daftar })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Hapus" }));
    const dialog = screen.getByRole("alertdialog");
    const judul = within(dialog).getByRole("heading").textContent;
    fireEvent.change(within(dialog).getByLabelText("Alasan (wajib)"), { target: { value: "konten usang" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Hapus" }));
    expect(await within(dialog).findByText("Konten belum dihapus")).toBeTruthy();
    await waitFor(() => { expect(screen.queryByRole("table")).toBeNull(); });
    expect(judul).toContain(konten().title);
    expect(within(dialog).getByRole("heading").textContent).toBe(judul);
  });

  test("editor: 422 delete_reason di bawah isian alasan; Batal menutup dan membersihkan galat", async () => {
    const dialog = await kirimDariEditor(() => gagal(422, amplopGalat(RC.dataTidakValid, ALASAN_PANJANG)));
    expect(await within(dialog).findByText("Alasan paling banyak 500 karakter")).toBeTruthy();
    expect(within(dialog).queryByText("Konten belum dihapus")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Hapus" }));
    expect(within(screen.getByRole("alertdialog")).queryByText("Alasan paling banyak 500 karakter")).toBeNull();
  });
});
