// trace: ADR-032 7.3 (peran Verifikator, J3 bukti kewenangan, pemisahan tugas, masa tunggu); US-1904 AC9; rancangan A32-T15 §3.4, K-14, K-15, K-16; ADR-018 butir 3; W9
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { AntreanPemulihan } from "./AntreanPemulihan.tsx";
import { ID, SEKARANG, URL_BUKTI, detail, gagal, klienUji, ok, pelanggaranA11y, verifikasi } from "./testing/data.ts";

const VER = ["Verifikator"] as const;
const TEKS_NONAKTIF_SETUJUI = "\"Setujui\" nonaktif sampai bukti kewenangan dibuka di tampilan ini dan kecocokan nama dinyatakan.";

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error"), info: vi.spyOn(console, "info") };
beforeAll(() => {
  document.documentElement.lang = "id";
});
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
  localStorage.clear();
  sessionStorage.clear();
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

const terverifikasiJ3 = (o: Parameters<typeof verifikasi>[0] = {}, d: Parameters<typeof detail>[0] = {}) =>
  detail({ status: "verified", verifications: [verifikasi({ route: "j3", contact_name: "Sari A.", ...o })], ...d });
const terverifikasiJ1 = (o: Parameters<typeof verifikasi>[0] = {}) => detail({ status: "verified", verifications: [verifikasi({ route: "j1", ...o })] });

async function buka(o: Parameters<typeof klienUji>[0] = {}, subPeran: readonly string[] = VER) {
  const k = klienUji(o);
  const hasil = render(<AntreanPemulihan csrfToken="csrf" subPeran={subPeran} klien={k} jam={() => SEKARANG} />);
  fireEvent.click(await screen.findByRole("button", { name: /Buka permintaan/ }));
  const panel = await screen.findByRole("region", { name: "Detail permintaan" });
  await within(panel).findByText(/Membuka detail ini tercatat/);
  return { panel, container: hasil.container };
}

function tombolSetujui(panel: HTMLElement): HTMLButtonElement {
  return within(panel).getByRole<HTMLButtonElement>("button", { name: "Setujui" });
}

function alasanDari(el: HTMLElement): string | null | undefined {
  return document.getElementById(el.getAttribute("aria-describedby") ?? "")?.textContent;
}

describe("aksi Verifikator J3 (P9, K-15)", () => {
  test("ringkasan verifikasi dasar, penerima di samping bukti, teks masa tunggu; Setujui nonaktif beralasan; kotak tidak tercentang", async () => {
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3()) });
    expect(within(panel).getByText("Diverifikasi lewat J3 oleh Layanan Pelanggan (bukan Anda)")).toBeTruthy();
    expect(within(panel).getByText("Penerima telepon balik: Sari A.", { selector: "p" })).toBeTruthy();
    expect(within(panel).getByRole("button", { name: "Buka bukti kewenangan" })).toBeTruthy();
    expect(within(panel).getByText("Sesudah disetujui, masa tunggu dimulai. Pemilik akun dan HR lain diberi tahu dan dapat membatalkan.")).toBeTruthy();
    const kotak = within(panel).getByLabelText<HTMLInputElement>("Nama pada bukti kewenangan cocok dengan penerima telepon balik");
    expect(kotak.checked).toBe(false);
    expect(tombolSetujui(panel).disabled).toBe(true);
    expect(alasanDari(tombolSetujui(panel))).toBe(TEKS_NONAKTIF_SETUJUI);
  });

  test("negatif: kotak dicentang tanpa membuka bukti → Setujui tetap nonaktif; bukti dibuka tanpa kotak → tetap nonaktif", async () => {
    const setujui = vi.fn(() => ok(null));
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3()), setujui });
    fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
    expect(tombolSetujui(panel).disabled).toBe(true);
    fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    expect(tombolSetujui(panel).disabled).toBe(true);
    fireEvent.click(tombolSetujui(panel));
    expect(setujui).not.toHaveBeenCalled();
  });

  test("buka bukti (POST URL) lalu nyatakan kecocokan → Setujui aktif dan mengirim registrant_match=true", async () => {
    const buktiUrl = vi.fn(() => klienUji().buktiUrl(ID));
    const setujui = vi.fn(() => ok(null));
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3()), buktiUrl, setujui });
    expect(buktiUrl).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    const tautan = await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    expect(buktiUrl).toHaveBeenCalledWith(ID);
    expect(tautan.getAttribute("href")).toBe(URL_BUKTI);
    expect(tautan.getAttribute("target")).toBe("_blank");
    expect(tautan.getAttribute("rel")?.split(" ")).toEqual(expect.arrayContaining(["noopener", "noreferrer"]));
    expect(tautan.getAttribute("referrerpolicy")).toBe("no-referrer");
    fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
    expect(tombolSetujui(panel).disabled).toBe(false);
    fireEvent.click(tombolSetujui(panel));
    expect(await screen.findByText("Disetujui.")).toBeTruthy();
    expect(setujui).toHaveBeenCalledWith(ID, true);
  });

  test("negatif W9: URL bukti tidak masuk penyimpanan atau console, tidak tersisa sesudah panel ditutup, dan dilepas saat kedaluwarsa", async () => {
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3()) });
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
    for (const s of Object.values(konsol)) expect(JSON.stringify(s.mock.calls)).not.toContain("rahasia-uji");
    expect(document.body.innerHTML.split("rahasia-uji").length - 1).toBe(1);
    fireEvent.click(within(panel).getByRole("button", { name: "Tutup" }));
    expect(document.body.innerHTML).not.toContain("rahasia-uji");
    cleanup();
    const p2 = (await buka({ detail: () => ok(terverifikasiJ3()), buktiUrl: () => ok({ url: URL_BUKTI, expires_at: new Date(Date.now() + 300).toISOString(), mime_type: "image/png", size_bytes: 1 }) })).panel;
    fireEvent.click(within(p2).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(p2).findByRole("link", { name: /bukti kewenangan/ });
    await waitFor(() => { expect(document.body.innerHTML).not.toContain("rahasia-uji"); }, { timeout: 2000 });
  });

  test("negatif statis W9: komponen bukti tanpa penyimpanan, console, window.open, atau konteks global", () => {
    for (const berkas of ["TautanBukti.tsx", "AksiVerifikator.tsx"]) {
      const isi = readFileSync(join(dirname(fileURLToPath(import.meta.url)), berkas), "utf8");
      expect(isi).not.toMatch(/localStorage|sessionStorage|console\.|window\.open|createContext|indexedDB|document\.cookie/);
    }
  });

  test("negatif pemisahan tugas: verified_by_me atau recorded_by_me → Buka bukti dan Setujui nonaktif dengan alasan, URL bukti tidak diminta", async () => {
    for (const [o, d] of [[{ verified_by_me: true }, {}], [{}, { recorded_by_me: true }]] as const) {
      const buktiUrl = vi.fn(() => klienUji().buktiUrl(ID));
      const { panel } = await buka({ detail: () => ok(terverifikasiJ3(o, d)), buktiUrl });
      const tombolBukti = within(panel).getByRole<HTMLButtonElement>("button", { name: "Buka bukti kewenangan" });
      expect(tombolBukti.disabled).toBe(true);
      expect(alasanDari(tombolBukti)).toBe("Permintaan ini tidak dapat Anda proses (pemisahan tugas)");
      fireEvent.click(tombolBukti);
      fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
      expect(buktiUrl).not.toHaveBeenCalled();
      expect(within(panel).queryByRole("link", { name: /bukti kewenangan/ })).toBeNull();
      expect(tombolSetujui(panel).disabled).toBe(true);
      expect(alasanDari(tombolSetujui(panel))).toBe("Permintaan ini tidak dapat Anda proses (pemisahan tugas)");
      cleanup();
    }
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3({ verified_by_me: true })) });
    expect(within(panel).getByText("Diverifikasi lewat J3 oleh Layanan Pelanggan (oleh Anda)")).toBeTruthy();
  });

  test("negatif kedaluwarsa: URL bukti kedaluwarsa → Setujui nonaktif lagi sampai bukti dibuka ulang", async () => {
    const setujui = vi.fn(() => ok(null));
    const { panel } = await buka({
      detail: () => ok(terverifikasiJ3()),
      buktiUrl: () => ok({ url: URL_BUKTI, expires_at: new Date(Date.now() + 300).toISOString(), mime_type: "image/png", size_bytes: 1 }),
      setujui,
    });
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
    expect(tombolSetujui(panel).disabled).toBe(false);
    await waitFor(() => { expect(tombolSetujui(panel).disabled).toBe(true); }, { timeout: 2000 });
    expect(alasanDari(tombolSetujui(panel))).toBe(TEKS_NONAKTIF_SETUJUI);
    expect(within(panel).queryByRole("link", { name: /bukti kewenangan/ })).toBeNull();
    fireEvent.click(tombolSetujui(panel));
    expect(setujui).not.toHaveBeenCalled();
  });

  test("negatif pemisahan tugas: recorded_by_me (pencatat permintaan) → Setujui nonaktif dengan alasan, J3 dan J1", async () => {
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3({}, { recorded_by_me: true })) });
    expect(tombolSetujui(panel).disabled).toBe(true);
    expect(alasanDari(tombolSetujui(panel))).toBe("Permintaan ini tidak dapat Anda proses (pemisahan tugas)");
    cleanup();
    const setujui = vi.fn(() => ok(null));
    const p2 = (await buka({ detail: () => ok(detail({ status: "verified", recorded_by_me: true, verifications: [verifikasi({ route: "j1" })] })), setujui })).panel;
    expect(tombolSetujui(p2).disabled).toBe(true);
    expect(alasanDari(tombolSetujui(p2))).toBe("Permintaan ini tidak dapat Anda proses (pemisahan tugas)");
    fireEvent.click(tombolSetujui(p2));
    expect(setujui).not.toHaveBeenCalled();
  });

  test("422 persetujuan → pesan bukti kewenangan", async () => {
    const { panel } = await buka({
      detail: () => ok(terverifikasiJ3()),
      setujui: () => gagal(422, amplopGalat(RC.dataTidakValid, [{ field: "authority_proof", code: "not_viewed", message: "Buka bukti" }], "Data tidak valid"), "setujui"),
    });
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    fireEvent.click(within(panel).getByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik"));
    fireEvent.click(tombolSetujui(panel));
    expect((await within(panel).findByRole("alert")).textContent).toContain("Buka bukti kewenangan lebih dulu dan nyatakan kecocokan nama.");
  });

  test("403 untuk sub-peran lain → pesan akses", async () => {
    const { panel } = await buka({ detail: () => ok(terverifikasiJ1()), setujui: () => gagal(403, amplopGalat(RC.tidakDiizinkan, undefined, "Akses ditolak"), "setujui") });
    fireEvent.click(tombolSetujui(panel));
    expect((await within(panel).findByRole("alert")).textContent).toContain("Akun Anda tidak memiliki akses ke tindakan ini.");
  });
});

describe("aksi Verifikator J1, tolak, tutup, batal (P9)", () => {
  test("J1: tanpa bukti dan kotak; Setujui langsung aktif tanpa registrant_match", async () => {
    const setujui = vi.fn(() => ok(null));
    const buktiUrl = vi.fn(() => klienUji().buktiUrl(ID));
    const { panel } = await buka({ detail: () => ok(terverifikasiJ1()), setujui, buktiUrl });
    expect(within(panel).getByText("Diverifikasi lewat J1 oleh Layanan Pelanggan (bukan Anda)")).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Buka bukti kewenangan" })).toBeNull();
    expect(within(panel).queryByLabelText("Nama pada bukti kewenangan cocok dengan penerima telepon balik")).toBeNull();
    fireEvent.click(tombolSetujui(panel));
    await waitFor(() => { expect(setujui).toHaveBeenCalledWith(ID, undefined); });
    expect(buktiUrl).not.toHaveBeenCalled();
  });

  test("Tolak: alasan K-16 wajib dipilih; terkirim dengan kode alasan", async () => {
    const tolak = vi.fn(() => ok(null));
    const { panel } = await buka({ detail: () => ok(terverifikasiJ1()), tolak });
    fireEvent.click(within(panel).getByRole("button", { name: "Tolak…" }));
    const p = within(panel).getByRole("group", { name: "Tolak permintaan ini?" });
    expect(within(p).getAllByRole("option").map((o) => o.textContent)).toEqual(["Pilih alasan", "Verifikasi gagal", "Identitas tidak cocok", "Permintaan ganda", "Lainnya"]);
    fireEvent.click(within(p).getByRole("button", { name: "Ya, tolak" }));
    expect(await within(p).findByText("Pilih alasan untuk menolak.")).toBeTruthy();
    expect(tolak).not.toHaveBeenCalled();
    fireEvent.change(within(p).getByLabelText("Alasan penolakan"), { target: { value: "identity_mismatch" } });
    fireEvent.click(within(p).getByRole("button", { name: "Ya, tolak" }));
    expect(await screen.findByText("Ditolak.")).toBeTruthy();
    expect(tolak).toHaveBeenCalledWith(ID, "identity_mismatch");
  });

  test("Tutup sebagai penyalahgunaan untuk Baru, Menunggu verifikasi, Terverifikasi; tidak untuk Disetujui (Batalkan tetap ada)", async () => {
    for (const status of ["new", "awaiting_verification", "verified"] as const) {
      const tutup = vi.fn(() => ok(null));
      const { panel } = await buka({ detail: () => ok(detail({ status, verifications: status === "verified" ? [verifikasi()] : [] })), tutupPenyalahgunaan: tutup });
      fireEvent.click(within(panel).getByRole("button", { name: "Tutup sebagai penyalahgunaan" }));
      fireEvent.click(within(panel).getByRole("button", { name: "Ya, tutup" }));
      expect(await screen.findByText("Ditutup sebagai penyalahgunaan.")).toBeTruthy();
      expect(tutup).toHaveBeenCalledWith(ID);
      cleanup();
    }
    const { panel } = await buka({ detail: () => ok(detail({ status: "approved", approved_at: "2027-03-02T03:00:00Z", verifications: [verifikasi()] })) });
    expect(within(panel).queryByRole("button", { name: "Tutup sebagai penyalahgunaan" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Tolak…" })).toBeNull();
    expect(within(panel).getByRole("button", { name: "Batalkan" })).toBeTruthy();
  });

  test("Layanan Pelanggan saja tidak ditawari aksi Verifikator", async () => {
    const { panel } = await buka({ detail: () => ok(terverifikasiJ3()) }, ["Layanan Pelanggan"]);
    for (const n of ["Setujui", "Tolak…", "Tutup sebagai penyalahgunaan", "Buka bukti kewenangan"]) expect(within(panel).queryByRole("button", { name: n })).toBeNull();
  });

  test("axe: aksi Verifikator J3 sesudah bukti dibuka dan panel tolak", async () => {
    const { panel, container } = await buka({ detail: () => ok(terverifikasiJ3()) });
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti kewenangan" }));
    await within(panel).findByRole("link", { name: /bukti kewenangan/ });
    fireEvent.click(within(panel).getByRole("button", { name: "Tolak…" }));
    expect(await pelanggaranA11y(container)).toEqual([]);
  });
});
