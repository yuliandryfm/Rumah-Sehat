import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { KlienCms } from "../../lib/cms/klien.ts";
import { galat } from "../../lib/cms/klien.ts";
import { SPEK_SLOT, URUTAN_SLOT, type Konten } from "../../lib/cms/model.ts";
import { DaftarKonten } from "./DaftarKonten.tsx";
import { EditorKonten } from "./EditorKonten.tsx";

const router = vi.hoisted(() => ({ replace: vi.fn() }));
vi.mock("next/navigation", () => ({ usePathname: () => "/konten", useRouter: () => router }));

afterEach(() => {
  cleanup();
  router.replace.mockReset();
});

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const konten = (o: Partial<Konten> = {}): Konten => ({
  content_id: ID,
  title: "Banner keamanan halaman Kontak",
  content_type: "site_text",
  channel: "site",
  site_page: "contact",
  text_slot: "security_banner",
  text_fields: { title: "Jaga keamanan akun Anda", text: "Jangan bagikan OTP." },
  display_status: "draft",
  editorial_status: "draft",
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

describe("spek slot teks situs (CR-043)", () => {
  test("kunci slot sama dengan enum TextSlot di openapi/backoffice.json dan batas isian masuk akal", () => {
    const sini = dirname(fileURLToPath(import.meta.url));
    const spek = JSON.parse(readFileSync(join(sini, "../../../../../openapi/backoffice.json"), "utf8")) as {
      components: { schemas: { TextSlot: { enum: string[] } } };
    };
    expect([...URUTAN_SLOT].sort()).toEqual([...spek.components.schemas.TextSlot.enum].sort());
    for (const s of URUTAN_SLOT) {
      expect(SPEK_SLOT[s].isian.length).toBeGreaterThan(0);
      for (const i of SPEK_SLOT[s].isian) expect(i.maks).toBeGreaterThan(0);
    }
  });
});

describe("EditorKonten: teks situs", () => {
  const pilihJenisTeks = () => { fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "site_text" } }); };

  test("memilih jenis Teks situs menampilkan slot dan isian, menyembunyikan Markdown, kanal, halaman, dan gambar", () => {
    render(<EditorKonten csrfToken="c" klien={klienUji()} />);
    pilihJenisTeks();
    expect(screen.getByLabelText("Slot teks")).toBeDefined();
    expect(screen.getByLabelText("Kartu 1: label")).toBeDefined();
    expect(screen.queryByLabelText("Isi (Markdown)")).toBeNull();
    expect(screen.queryByLabelText("Kanal")).toBeNull();
    expect(screen.queryByLabelText("Halaman situs tujuan")).toBeNull();
    expect(screen.queryByTitle("Pratinjau konten")).toBeNull();
  });

  test("draf baru dimulai dari teks yang sedang tayang; simpan mengirim slot dan isian tanpa body/gambar", async () => {
    const buat = vi.fn(() => ok(konten()));
    const tayang = konten({ display_status: "live", text_slot: "security_banner", text_fields: { title: "Judul tayang", text: "Teks tayang" } });
    const daftar = vi.fn(() => ok({ items: [tayang], hasMore: false, nextCursor: null }));
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat, daftar })} />);
    pilihJenisTeks();
    fireEvent.change(screen.getByLabelText("Slot teks"), { target: { value: "security_banner" } });
    await waitFor(() => { expect(screen.getByLabelText<HTMLInputElement>("Judul", { selector: "input[maxlength='120']" }).value).toBe("Judul tayang"); });
    expect(daftar).toHaveBeenCalledWith({ status: "live", content_type: "site_text" });
    fireEvent.change(screen.getByLabelText("Teks", { selector: "input" }), { target: { value: "  Teks baru  " } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    await waitFor(() => { expect(router.replace).toHaveBeenCalledWith(`/konten/${ID}`); });
    expect(buat).toHaveBeenCalledWith({
      title: "",
      content_type: "site_text",
      channel: "site",
      site_page: null,
      body: null,
      category: null,
      link_target_type: null,
      link_target_ref: null,
      image_alt_text: null,
      text_slot: "security_banner",
      text_fields: { title: "Judul tayang", text: "Teks baru" },
    });
  });

  test("galat per isian dari API tampil di isian terkait sebagai teks (bukan HTML); isian lain tidak ikut galat", async () => {
    const pesan = "Hanya teks polos <b>tebal</b>";
    const ubah = vi.fn(() => gagal(422, amplopGalat(RC.dataTidakValid, [{ field: "text_fields.title", code: "html_not_allowed", message: pesan }])));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ubah })} />);
    await screen.findByLabelText("Slot teks");
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    const teks = await screen.findByText(pesan);
    expect(teks.querySelector("b")).toBeNull();
    expect(document.querySelectorAll(".rs-field__error").length).toBe(1);
  });

  test("pratinjau menampilkan isian sebagai teks polos, termasuk bila berisi tanda HTML", async () => {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji()} />);
    const judul = await screen.findByLabelText("Judul", { selector: "input[maxlength='120']" });
    fireEvent.change(judul, { target: { value: "<img src=x onerror=alert(1)>" } });
    const pratinjau = screen.getByRole("heading", { name: "Pratinjau" }).closest("section") ?? document.body;
    expect(within(pratinjau).getByText("<img src=x onerror=alert(1)>")).toBeDefined();
    expect(pratinjau.querySelector("img")).toBeNull();
  });

  test("memuat teks situs yang ada mengisi slot dan isian; hanya draf yang dapat diubah", async () => {
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ambil: () => ok(konten({ display_status: "live", text_slot: "service_tabs", text_fields: { all: "Semua", all_services: "Semua layanan", consultation: "Konsultasi", clinic_lab: "Klinik & Lab", home_shopping: "Home & Belanja" } })) })} />);
    expect(await screen.findByText("Konten tidak dapat diubah")).toBeDefined();
    expect(screen.getByLabelText<HTMLSelectElement>("Slot teks").value).toBe("service_tabs");
    expect(screen.getByLabelText<HTMLInputElement>("Tab Klinik & Lab").value).toBe("Klinik & Lab");
    expect(screen.getByLabelText<HTMLInputElement>("Tab Klinik & Lab").matches(":disabled")).toBe(true);
    expect(screen.queryByRole("button", { name: "Simpan draf" })).toBeNull();
  });

  test("tayangkan teks situs: dialog menyebut teks versi lama berakhir; sub-peran lain (403) = Tidak ada akses", async () => {
    const ubah = vi.fn(() => ok(konten()));
    const jadwalkan = vi.fn(() => ok(konten({ display_status: "live", editorial_status: "scheduled" })));
    render(<EditorKonten csrfToken="c" kontenId={ID} klien={klienUji({ ubah, jadwalkan })} />);
    await screen.findByLabelText("Slot teks");
    fireEvent.click(screen.getByRole("button", { name: "Tayangkan" }));
    expect(within(screen.getByRole("alertdialog")).getByText(/Bila teks "Banner keamanan halaman Kontak" sedang memiliki versi tayang/)).toBeDefined();
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Tayangkan" }));
    await waitFor(() => { expect(jadwalkan).toHaveBeenCalledWith(ID, null, null); });
    cleanup();
    render(<EditorKonten csrfToken="c" klien={klienUji({ buat: () => gagal(403) })} />);
    pilihJenisTeks();
    fireEvent.click(screen.getByRole("button", { name: "Simpan draf" }));
    expect(await screen.findByText("Tidak ada akses")).toBeDefined();
  });
});

describe("DaftarKonten: saringan jenis", () => {
  test("jenis Teks situs diteruskan ke API dan baris memakai label jenis", async () => {
    const daftar = vi.fn(() => ok({ items: [konten()], hasMore: false, nextCursor: null }));
    render(<DaftarKonten csrfToken="c" klien={klienUji({ daftar })} />);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Jenis"), { target: { value: "site_text" } });
    await waitFor(() => { expect(daftar).toHaveBeenLastCalledWith({ content_type: "site_text" }); });
    expect((await screen.findAllByText("Teks situs")).length).toBeGreaterThan(0);
  });
});
