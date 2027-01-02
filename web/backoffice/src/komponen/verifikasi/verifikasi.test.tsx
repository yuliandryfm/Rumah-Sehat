import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { buatCsp, originUnggahDariEnv } from "../../keamanan.ts";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { buatKlienVerifikasi, galat, type KlienVerifikasi } from "../../lib/verifikasi/klien.ts";
import { formatWib, nikTermasking, type Detail, type ItemAntrean } from "../../lib/verifikasi/model.ts";
import * as halaman from "../../app/(terautentikasi)/verifikasi/page.tsx";
import { PenyediaAntrean, type KlienBeranda } from "../PenyediaAntrean.tsx";
import { PanelVerifikasi } from "./PanelVerifikasi.tsx";

/** Klien Beranda penghitung (TD-593): memastikan hitungan tab dimuat ulang setelah keputusan. */
function klienHitung(ke: "identitas" | "persetujuan") {
  const hitung = { n: 0 };
  const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
  const klien: KlienBeranda = {
    identitas: () => (ke === "identitas" && (hitung.n += 1), ok({ items: [], hasMore: false })),
    perusahaan: () => ok({ items: [], hasMore: false }),
    pemulihan: () => ok({ items: [], hasMore: false }),
    persetujuan: () => (ke === "persetujuan" && (hitung.n += 1), ok([])),
    ringkasanMutasi: () => ok({ pending_count: 0, follow_up_count: 0, unallocated_idr: 0 }),
    ringkasanAntrean: () => ok({ as_of: "2027-03-01T00:00:00Z", queues: [] }),
    keputusan: () => ok({ total: 0, dates: [], daily_totals: [], series: [] }),
    invoiceTerlambat: () => ok({ as_of_date: "2027-03-01", overdue_count: 0, overdue_total_idr: 0, items: [] }),
  };
  return { klien, hitung };
}


const NIK = "9900000000000003";
const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const URL_FOTO = "https://neo.example.test/dok/abc?X-Sig=rahasia";
const URL_SWAFOTO = "https://neo.example.test/dok/swa?X-Sig=rahasia";
/** Pengajuan KTP pemilik akun (KEPUTUSAN-4007: swafoto hanya untuk pemilik akun). */
const pemilikKtp = (o: Partial<Detail> = {}): Detail =>
  detail({ is_account_owner: true, document_type: "ktp", relationship: null, account_owner: null, birth_date: "1990-01-01", ...o });

const item = (o: Partial<ItemAntrean> = {}): ItemAntrean => ({
  identity_verification_request_id: ID,
  care_recipient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  is_account_owner: false,
  full_name: "Citra",
  birth_date: "2018-02-03",
  sex: "female",
  document_type: "kk",
  trigger_type: "document_submitted",
  nik_last4: "0003",
  submitted_at: "2027-03-01T01:01:00Z",
  ...o,
});
const detail = (o: Partial<Detail> = {}): Detail => ({
  identity_verification_request_id: ID,
  care_recipient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  is_account_owner: false,
  full_name: "Citra",
  birth_date: "2018-02-03",
  sex: "female",
  document_type: "kk",
  trigger_type: "document_submitted",
  nik: NIK,
  submitted_at: "2027-03-01T01:01:00Z",
  status: "pending",
  can_decide: true,
  requested_by_you: false,
  relationship: "child",
  account_owner: { full_name: "Dewi Pemilik", birth_date: "1988-07-09", identity_status: "approved" },
  has_selfie: false,
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) =>
  Promise.resolve(galat(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienVerifikasi> = {}): KlienVerifikasi {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    alasan: () =>
      ok([
        { code: "photo_unreadable", label: "Foto buram" },
        { code: "nik_unavailable", label: "NIK tidak tersedia" },
        { code: "other", label: "Lainnya" },
      ]),
    detail: () => ok(detail()),
    fotoUrl: () => ok({ url: URL_FOTO, expires_at: new Date(Date.now() + 60_000).toISOString(), mime_type: "image/jpeg", size_bytes: 10 }),
    swafotoUrl: () => ok({ url: URL_SWAFOTO, expires_at: new Date(Date.now() + 60_000).toISOString(), mime_type: "image/jpeg", size_bytes: 10 }),
    setujui: () => ok({ identity_verification_request_id: ID, status: "approved" as const }),
    tolak: () => ok({ identity_verification_request_id: ID, status: "rejected" as const }),
    ...o,
  };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
  vi.useRealTimers();
});

async function bukaPanel(k: KlienVerifikasi) {
  render(<PanelVerifikasi csrfToken="csrf" klien={k} />);
  fireEvent.click(await screen.findByRole("button", { name: /Periksa/ }));
  await screen.findByTestId("nik-lengkap");
}

describe("daftar antrean", () => {
  test("NIK termasking, jam berlabel WIB, tanpa NIK lengkap sebelum dibuka", async () => {
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("************0003")).toBeTruthy();
    expect(screen.getByText(/1 Mar 2027, 08.01 WIB/)).toBeTruthy();
    expect(document.body.textContent).not.toContain(NIK);
  });

  test("antrean kosong", async () => {
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji({ antrean: () => ok({ items: [], hasMore: false, nextCursor: null }) })} />);
    expect(await screen.findByText("Antrean kosong")).toBeTruthy();
  });

  test("muat lebih banyak menambah baris", async () => {
    const antrean = vi
      .fn()
      .mockImplementationOnce(() => ok({ items: [item()], hasMore: true, nextCursor: "c1" }))
      .mockImplementationOnce(() => ok({ items: [item({ identity_verification_request_id: "x2", full_name: "Budi" })], hasMore: false, nextCursor: null }));
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji({ antrean })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("Budi")).toBeTruthy();
    expect(antrean).toHaveBeenLastCalledWith("c1");
  });
});

describe("panel detail", () => {
  test("NIK lengkap hanya setelah dibuka; foto hanya setelah diminta, tanpa referrer dan dari URL bertanda tangan", async () => {
    const fotoUrl = vi.fn((id: string) => klienUji().fotoUrl(id));
    await bukaPanel(klienUji({ fotoUrl }));
    expect(screen.getByTestId("nik-lengkap").textContent).toContain(NIK);
    expect(document.querySelector("img")).toBeNull();
    expect(fotoUrl).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto dokumen" }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    const img = document.querySelector("img");
    expect(img?.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(img?.getAttribute("src")).toBe(URL_FOTO);
  });

  test("menutup panel membuang NIK lengkap dan foto dari DOM; tidak ada penyimpanan peramban", async () => {
    await bukaPanel(klienUji());
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto dokumen" }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    fireEvent.click(screen.getByRole("button", { name: "Tutup" }));
    expect(document.querySelector("img")).toBeNull();
    expect(document.body.textContent).not.toContain(NIK);
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  test("foto dilepas saat URL kedaluwarsa", async () => {
    const fotoUrl = () => ok({ url: URL_FOTO, expires_at: new Date(Date.now() + 50).toISOString(), mime_type: "image/jpeg", size_bytes: 1 });
    await bukaPanel(klienUji({ fotoUrl }));
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto dokumen" }));
    await waitFor(() => { expect(document.querySelector("img")).toBeNull(); expect(screen.getByRole("button", { name: "Tampilkan foto dokumen" })).toBeTruthy(); }, { timeout: 2000 });
  });

  test("galat memuat gambar tidak menampilkan URL", async () => {
    await bukaPanel(klienUji());
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto dokumen" }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    fireEvent.error(screen.getByAltText("Foto KK pengajuan"));
    expect(await screen.findByText("Foto tidak dapat dimuat")).toBeTruthy();
    expect(document.body.innerHTML).not.toContain("rahasia");
  });

  // trace: KEPUTUSAN-4007 (Verifikator mencocokkan swafoto memegang KTP dengan foto KTP; setiap pembukaan lewat URL bertanda tangan)
  test("swafoto memegang KTP tampil berdampingan dengan foto KTP dan dibuang saat panel ditutup", async () => {
    const swafotoUrl = vi.fn((id: string) => klienUji().swafotoUrl(id));
    await bukaPanel(klienUji({ detail: () => ok(pemilikKtp({ has_selfie: true })), swafotoUrl }));
    expect(screen.getByText("Disertakan")).toBeTruthy();
    expect(screen.getByText(/Pastikan wajah di swafoto sama dengan foto di KTP/)).toBeTruthy();
    expect(swafotoUrl).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto KTP dan swafoto" }));
    const swa = await screen.findByAltText("Swafoto pasien memegang KTP");
    expect(swa.getAttribute("src")).toBe(URL_SWAFOTO);
    expect(swa.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(screen.getByAltText("Foto KTP pengajuan").getAttribute("src")).toBe(URL_FOTO);
    expect(swafotoUrl).toHaveBeenCalledWith(ID);
    fireEvent.click(screen.getByRole("button", { name: "Tutup" }));
    expect(document.querySelector("img")).toBeNull();
  });

  // trace: KEPUTUSAN-4007 (swafoto yang disertakan wajib terlihat sebelum Setujui; gagal muat tidak boleh tampak seperti tanpa swafoto)
  test("swafoto gagal dimuat: foto KTP tidak ditampilkan sendiri, tombol Tampilkan tetap ada, Setujui nonaktif sampai swafoto tampil", async () => {
    let gagalSekali = true;
    const swafotoUrl = vi.fn((id: string) => {
      if (gagalSekali) {
        gagalSekali = false;
        return gagal(503);
      }
      return klienUji().swafotoUrl(id);
    });
    await bukaPanel(klienUji({ detail: () => ok(pemilikKtp({ has_selfie: true })), swafotoUrl }));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setujui" }).disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Tolak" }).disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto KTP dan swafoto" }));
    await waitFor(() => { expect(swafotoUrl).toHaveBeenCalledTimes(1); });
    const ulang = await screen.findByRole("button", { name: "Tampilkan foto KTP dan swafoto" });
    expect(document.querySelector("img")).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setujui" }).disabled).toBe(true);
    fireEvent.click(ulang);
    expect(await screen.findByAltText("Swafoto pasien memegang KTP")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setujui" }).disabled).toBe(false);
  });

  // trace: KEPUTUSAN-4007 (pengajuan pemilik akun tanpa swafoto tetap dapat diputuskan; tidak ada URL swafoto diminta)
  test("pengajuan pemilik akun tanpa swafoto: ditandai dan tidak meminta URL swafoto", async () => {
    const swafotoUrl = vi.fn((id: string) => klienUji().swafotoUrl(id));
    await bukaPanel(klienUji({ detail: () => ok(pemilikKtp()), swafotoUrl }));
    expect(screen.getByText("Tidak disertakan")).toBeTruthy();
    expect(screen.getByText(/Hasil lab program perusahaan tidak dirilis/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Tampilkan foto dokumen" }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    expect(document.querySelectorAll("img").length).toBe(1);
    expect(swafotoUrl).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Setujui" })).toBeTruthy();
  });

  test("pengajuan yang tidak lagi menunggu: tanpa tombol keputusan", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, status: "approved" })) }));
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak" })).toBeNull();
    expect(screen.getByText("Pengajuan ini tidak menunggu keputusan lagi.")).toBeTruthy();
  });

  test("pengajuan pending tetapi tidak berwenang: pesan netral, bukan 'tidak menunggu'", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, status: "pending" })) }));
    expect(await screen.findByText(/Anda tidak dapat memutuskan pengajuan ini/)).toBeTruthy();
    expect(screen.queryByText("Pengajuan ini tidak menunggu keputusan lagi.")).toBeNull();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak" })).toBeNull();
    // NEGATIF TD-831: tanpa tanda buatan sendiri, alasan perbaikan data tidak ditampilkan.
    expect(screen.queryByText(/perbaikan data oleh Anda/)).toBeNull();
  });

  test("pengajuan buatan sendiri (perbaikan data Petugas PDP): alasan dijelaskan, tanpa tombol keputusan (TD-831)", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, status: "pending", requested_by_you: true })) }));
    expect(await screen.findByText("Pengajuan ini terbuka karena perbaikan data oleh Anda")).toBeTruthy();
    expect(screen.getByText(/harus diputuskan Verifikator lain/)).toBeTruthy();
    expect(screen.queryByText(/Anda tidak dapat memutuskan pengajuan ini/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak" })).toBeNull();
  });

  test("tanda buatan sendiri diabaikan bila pengajuan tidak lagi menunggu", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, status: "approved", requested_by_you: true })) }));
    expect(screen.getByText("Pengajuan ini tidak menunggu keputusan lagi.")).toBeTruthy();
    expect(screen.queryByText(/perbaikan data oleh Anda/)).toBeNull();
  });
});

// trace: US-201 AC4 (layar): pengajuan anak dengan KK memuat hubungan dan pemilik akun untuk dicocokkan dengan KK.
describe("pemilik akun pada pengajuan anggota keluarga (AC4)", () => {
  const pemilik = { full_name: "Dewi Pemilik", birth_date: "1988-07-09", identity_status: "approved" as const };

  test("KK anak: hubungan, nama, tanggal lahir, dan status identitas pemilik akun tampil; petunjuk mencocokkan", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ relationship: "child", account_owner: pemilik })) }));
    const data = screen.getByRole("region", { name: "Detail pengajuan" });
    expect(within(data).getByText("Hubungan")).toBeTruthy();
    expect(within(data).getByText("Anak")).toBeTruthy();
    const blok = within(data).getByRole("region", { name: "Pemilik akun" });
    expect(within(blok).getByText("Dewi Pemilik")).toBeTruthy();
    expect(within(blok).getByText("9 Jul 1988")).toBeTruthy();
    expect(within(blok).getByText("Disetujui")).toBeTruthy();
    expect(within(blok).queryByText(/belum terverifikasi/)).toBeNull();
    expect(screen.getByText(/Cocokkan nama dan tanggal lahir pemilik akun di atas/)).toBeTruthy();
  });

  test("identitas pemilik akun belum diajukan atau menunggu: diberi catatan belum terverifikasi", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ relationship: "child", account_owner: { ...pemilik, identity_status: null } })) }));
    let blok = screen.getByRole("region", { name: "Pemilik akun" });
    expect(within(blok).getByText("Belum mengajukan")).toBeTruthy();
    expect(within(blok).getByText(/belum terverifikasi/)).toBeTruthy();
    cleanup();
    await bukaPanel(klienUji({ detail: () => ok(detail({ relationship: "child", account_owner: { ...pemilik, identity_status: "pending" } })) }));
    blok = screen.getByRole("region", { name: "Pemilik akun" });
    expect(within(blok).getByText("Menunggu verifikasi")).toBeTruthy();
    expect(within(blok).getByText(/belum terverifikasi/)).toBeTruthy();
  });

  test("NEGATIF: pengajuan pemilik akun tanpa blok pemilik akun dan tanpa hubungan", async () => {
    await bukaPanel(
      klienUji({ detail: () => ok(detail({ is_account_owner: true, document_type: "ktp", relationship: null, account_owner: null })) }),
    );
    expect(screen.queryByRole("region", { name: "Pemilik akun" })).toBeNull();
    expect(screen.queryByText("Hubungan")).toBeNull();
    expect(screen.queryByText(/Cocokkan nama/)).toBeNull();
  });
});

describe("keputusan", () => {
  test("setujui memanggil API dan menyegarkan antrean", async () => {
    const setujui = vi.fn((id: string) => klienUji().setujui(id));
    const antrean = vi
      .fn()
      .mockImplementationOnce(() => ok({ items: [item()], hasMore: false, nextCursor: null }))
      .mockImplementationOnce(() => ok({ items: [], hasMore: false, nextCursor: null }));
    await bukaPanel(klienUji({ setujui, antrean }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText("Pengajuan disetujui. Status baru tampil di aplikasi pasien.")).toBeTruthy();
    expect(setujui).toHaveBeenCalledWith(ID);
    expect(await screen.findByText("Antrean kosong")).toBeTruthy();
    expect(document.body.textContent).not.toContain(NIK);
  });

  test("setujui memuat ulang hitungan tab (TD-593); gagal memutuskan tidak memuat ulang", async () => {
    const { klien: kb, hitung } = klienHitung("identitas");
    const render1 = (k: KlienVerifikasi) =>
      render(
        <PenyediaAntrean csrfToken="csrf" subPeran={["Verifikator"]} klien={kb}>
          <PanelVerifikasi csrfToken="csrf" klien={k} />
        </PenyediaAntrean>,
      );
    render1(klienUji({ setujui: () => gagal(409, RC.nikTerpakai) }));
    fireEvent.click(await screen.findByRole("button", { name: /Periksa/ }));
    await screen.findByTestId("nik-lengkap");
    const awal = hitung.n;
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await screen.findByText("NIK sudah dipakai");
    expect(hitung.n).toBe(awal);
    cleanup();
    const { klien: kb2, hitung: h2 } = klienHitung("identitas");
    render(
      <PenyediaAntrean csrfToken="csrf" subPeran={["Verifikator"]} klien={kb2}>
        <PanelVerifikasi csrfToken="csrf" klien={klienUji()} />
      </PenyediaAntrean>,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Periksa/ }));
    await screen.findByTestId("nik-lengkap");
    const sebelum = h2.n;
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await screen.findByText("Pengajuan disetujui. Status baru tampil di aplikasi pasien.");
    await waitFor(() => {
      expect(h2.n).toBeGreaterThan(sebelum);
    });
  });

  test("tolak tanpa alasan ditolak di klien; daftar alasan dari API", async () => {
    const tolak = vi.fn((id: string, k: string, t: string) => klienUji().tolak(id, k, t));
    await bukaPanel(klienUji({ tolak }));
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(screen.getByText("Pilih alasan untuk menolak.")).toBeTruthy();
    expect(tolak).not.toHaveBeenCalled();
    const pilih = screen.getByLabelText("Alasan penolakan");
    expect(within(pilih).getAllByRole("option").map((o) => o.textContent)).toEqual(["Pilih alasan", "Foto buram", "NIK tidak tersedia", "Lainnya"]);
  });

  test("alasan Lainnya wajib keterangan; lalu terkirim dengan reason_code dan keterangan", async () => {
    const tolak = vi.fn((id: string, k: string, t: string) => klienUji().tolak(id, k, t));
    await bukaPanel(klienUji({ tolak }));
    fireEvent.change(screen.getByLabelText("Alasan penolakan"), { target: { value: "other" } });
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(screen.getByText("Keterangan wajib diisi untuk alasan Lainnya.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/Keterangan tambahan/), { target: { value: "Sudut terpotong" } });
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    await screen.findByText(/Pengajuan ditolak/);
    expect(tolak).toHaveBeenCalledWith(ID, "other", "Sudut terpotong");
  });

  test("3204 sudah diputuskan: pesan, tombol hilang, antrean disegarkan", async () => {
    const antrean = vi.fn(() => klienUji().antrean());
    await bukaPanel(klienUji({ antrean, setujui: () => gagal(409, RC.sudahDiputuskan) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText("Pengajuan sudah diputuskan")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(antrean).toHaveBeenCalledTimes(2);
  });

  test("3203 NIK terpakai: Setujui nonaktif dan alasan nik_unavailable terpilih", async () => {
    await bukaPanel(klienUji({ setujui: () => gagal(409, RC.nikTerpakai) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText("NIK sudah dipakai")).toBeTruthy();
    expect(screen.getByLabelText<HTMLSelectElement>("Alasan penolakan").value).toBe("nik_unavailable");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setujui" }).disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Tolak" }).disabled).toBe(false);
  });

  test("3205 pemisahan tugas: pesan dan tombol keputusan tidak tersedia", async () => {
    await bukaPanel(klienUji({ tolak: () => gagal(409, RC.pemisahanTugas) }));
    fireEvent.change(screen.getByLabelText("Alasan penolakan"), { target: { value: "photo_unreadable" } });
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(await screen.findByText(/pemisahan tugas/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak" })).toBeNull();
  });
});

describe("negatif", () => {
  test("403 pada antrean: layar tanpa akses, tanpa data", async () => {
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403), alasan: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });

  test("503 pada antrean dan galat membuka detail tampil sebagai pesan", async () => {
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji({ antrean: () => gagal(503) })} />);
    expect(await screen.findByText("Layanan sedang tidak tersedia. Coba lagi nanti.")).toBeTruthy();
    cleanup();
    render(<PanelVerifikasi csrfToken="csrf" klien={klienUji({ detail: () => gagal(404) })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Periksa/ }));
    expect(await screen.findByText("Pengajuan tidak ditemukan.")).toBeTruthy();
  });

  test("NIK tidak bocor ke console pada alur sukses maupun galat", async () => {
    await bukaPanel(klienUji({ setujui: () => gagal(409, RC.pemisahanTugas) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await screen.findByText(/pemisahan tugas/);
    for (const s of Object.values(konsol)) {
      expect(JSON.stringify(s.mock.calls)).not.toContain(NIK);
      expect(s).not.toHaveBeenCalled();
    }
  });
});

describe("klien dan galat", () => {
  test("galat memilih teks dari kode, bukan dari isi respons (isi tidak dipercaya)", () => {
    const g = galat(409, amplopGalat(RC.sudahDiputuskan, undefined, `NIK ${NIK} bocor`));
    expect(g.pesan).not.toContain(NIK);
    expect(g.kode).toBe(RC.sudahDiputuskan);
    expect(galat(500, { metadata: { message: NIK } }).pesan).toBe("Permintaan gagal. Coba lagi.");
  });

  test("mutasi membawa X-CSRF-Token; foto lewat POST ke BFF; badan tolak memuat reason_code dan note", async () => {
    const dipanggil: { url: string; method: string; csrf: string | null; body: string }[] = [];
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ url: new URL(r.url).pathname, method: r.method, csrf: r.headers.get("x-csrf-token"), body: await r.text() });
      return new Response(JSON.stringify(amplop({ url: "u" })), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as unknown as typeof fetch;
    const k = buatKlienVerifikasi("tok", { basis: "http://bff.test/bff", fetch: fetchUji });
    await k.setujui(ID);
    await k.tolak(ID, "other", " catatan ");
    await k.fotoUrl(ID);
    await k.detail(ID);
    expect(dipanggil.map((d) => `${d.method} ${d.url}`)).toEqual([
      `POST /bff/backoffice/v1/identity-verifications/${ID}/approve`,
      `POST /bff/backoffice/v1/identity-verifications/${ID}/reject`,
      `POST /bff/backoffice/v1/identity-verifications/${ID}/document-photo-url`,
      `GET /bff/backoffice/v1/identity-verifications/${ID}`,
    ]);
    expect(dipanggil.every((d) => d.csrf === "tok")).toBe(true);
    expect(JSON.parse(dipanggil[1]?.body ?? "")).toEqual({ reason_code: "other", note: "catatan" });
  });

  test("galat jaringan menjadi 503 terkendali", async () => {
    const k = buatKlienVerifikasi("t", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch });
    expect(await k.antrean()).toMatchObject({ ok: false, status: 503 });
  });
});

describe("model, navigasi, halaman, CSP", () => {
  test("formatWib berlabel WIB dan tidak bergantung zona peramban; nilai tak valid jadi tanda hubung", () => {
    expect(formatWib("2027-03-01T17:30:00Z")).toBe("2 Mar 2027, 00.30 WIB");
    expect(formatWib("bukan tanggal")).toBe("-");
    expect(formatWib(null)).toBe("-");
    expect(nikTermasking("0001")).toBe("************0001");
  });

  test("menu verifikasi hanya untuk sub-peran Verifikator", () => {
    expect(menuUntuk(["Verifikator"], ITEM_NAV).map((i) => i.href)).toContain("/verifikasi");
    for (const s of ["Konten", "Keuangan", "Layanan Pelanggan", "Auditor", "Petugas PDP", "Super Admin"]) {
      expect(menuUntuk([s], ITEM_NAV).map((i) => i.href)).not.toContain("/verifikasi");
    }
    expect(menuUntuk([], ITEM_NAV).map((i) => i.href)).not.toContain("/verifikasi");
  });

  test("halaman mengekspor komponen halaman", () => {
    expect(typeof halaman.default).toBe("function");
  });

  test("CSP: origin foto dokumen hanya di img-src, tidak melonggarkan sisanya", () => {
    const csp = buatCsp("n", false, null, "https://neo.example.test");
    expect(csp).toContain("img-src 'self' blob: https://neo.example.test;");
    expect(csp).toContain("connect-src 'self';");
    expect(csp).not.toMatch(/unsafe-/);
    expect(buatCsp("n")).toContain("img-src 'self' blob:;");
    expect(originUnggahDariEnv("http://neo.example.test", false)).toBeNull();
  });
});
