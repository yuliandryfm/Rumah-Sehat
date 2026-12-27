import { RC } from "@rs/api-client";
import { amplop, amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { ITEM_NAV, menuUntuk } from "../../lib/navigasi.ts";
import { buatKlienPerusahaan, galatPerusahaan, type KlienPerusahaan } from "../../lib/perusahaan/klien.ts";
import {
  nibTermasking,
  sumber,
  type DetailPerusahaan,
  type ItemAntreanPerusahaan,
} from "../../lib/perusahaan/model.ts";
import * as halaman from "../../app/(terautentikasi)/verifikasi-perusahaan/page.tsx";
import { PanelPerusahaan } from "./PanelPerusahaan.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";
import { pasangLayar } from "../fokus-panel-uji.ts";

const NIB = "9120000000099";
const NPWP = "012345678901234";
const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const VERSI = "a".repeat(64);
const URL_DOK = "https://neo.example.test/dok/abc?X-Sig=rahasia";

const item = (o: Partial<ItemAntreanPerusahaan> = {}): ItemAntreanPerusahaan => ({
  corporate_client_id: ID,
  legal_name: "PT Sintetis Sejahtera",
  nib: NIB,
  origin: "self_registered",
  submission_round: 1,
  submitted_at: "2027-03-01T01:01:00Z",
  ...o,
});
const detail = (o: Partial<DetailPerusahaan> = {}): DetailPerusahaan => ({
  corporate_client_id: ID,
  legal_name: "PT Sintetis Sejahtera",
  nib: NIB,
  npwp: NPWP,
  office_address: "Jl. Contoh 1, Jakarta",
  office_phone: "02100000000",
  status: "pending_verification",
  origin: "self_registered",
  submission_round: 1,
  submitted_at: "2027-03-01T01:01:00Z",
  documents: ["nib", "npwp", "authority_proof"],
  documents_version: VERSI,
  can_decide: true,
  nib_used_by_other_company: false,
  corrected_fields: [],
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, kode?: string) =>
  Promise.resolve(galatPerusahaan(status, kode === undefined ? {} : amplopGalat(kode)));

function klienUji(o: Partial<KlienPerusahaan> = {}): KlienPerusahaan {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    alasan: () => ok([{ code: "document_invalid", label: "Dokumen tidak valid" }]),
    detail: () => ok(detail()),
    dokumenUrl: () => ok({ url: URL_DOK, expires_at: new Date(Date.now() + 60_000).toISOString(), mime_type: "image/jpeg", size_bytes: 10 }),
    setujui: () => ok({ corporate_client_id: ID, status: "active" as const, submission_round: 1 }),
    tolak: () => ok({ corporate_client_id: ID, status: "rejected" as const, submission_round: 1 }),
    buat: () => ok({ corporate_client_id: ID, status: "active", corporate_member_id: ID, hr_account_id: ID, hr_invitation: "processing" }),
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

async function bukaPanel(k: KlienPerusahaan) {
  render(<PanelPerusahaan csrfToken="csrf" klien={k} />);
  fireEvent.click(await screen.findByRole("button", { name: /Buka\s*pengajuan/ }));
  await screen.findByTestId("npwp-lengkap");
}

describe("antrean", () => {
  // trace: TD-1542 (antrean verifikasi perusahaan di ponsel 390 px: Badan usaha dan Buka tetap; NIB, sumber, waktu berlabel)
  test("NIB termasking, jam WIB, tanpa NIB/NPWP lengkap sebelum dibuka; tautan ke Daftar perusahaan (US-1916 K1)", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji()} />);
    // NIB dan waktu di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(await screen.findAllByText("************0099")).toHaveLength(2);
    expect(screen.getAllByText(/1 Mar 2027, 08.01 WIB/)).toHaveLength(2);
    periksaTabelRingkas(screen.getByRole("table", { name: "Antrean verifikasi perusahaan" }), {
      tetap: ["Badan usaha", "Aksi"],
      sembunyi: ["Diajukan (WIB)", "NIB", "Sumber"],
      label: ["NIB", "Sumber", "Diajukan"],
    });
    expect(document.body.textContent).not.toContain(NIB);
    expect(document.body.textContent).not.toContain(NPWP);
    expect(screen.getByRole("link", { name: "Daftar perusahaan" }).getAttribute("href")).toBe("/perusahaan");
  });

  test("antrean kosong dan muat lebih banyak", async () => {
    const antrean = vi
      .fn()
      .mockImplementationOnce(() => ok({ items: [item()], hasMore: true, nextCursor: "c1" }))
      .mockImplementationOnce(() => ok({ items: [item({ corporate_client_id: "x2", legal_name: "CV Dua" })], hasMore: false, nextCursor: null }));
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ antrean })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Muat lebih banyak" }));
    expect(await screen.findByText("CV Dua")).toBeTruthy();
    expect(antrean).toHaveBeenLastCalledWith("c1");
    cleanup();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ antrean: () => ok({ items: [], hasMore: false, nextCursor: null }) })} />);
    expect(await screen.findByText("Antrean kosong")).toBeTruthy();
  });

  test("CR-035: penanda NIB dipakai perusahaan lain hanya pada pengajuan yang ditandai, tanpa data perusahaan lain", async () => {
    const antrean = () =>
      ok({
        items: [item(), item({ corporate_client_id: "x2", legal_name: "CV Dua", nib_used_by_other_company: true })],
        hasMore: false,
        nextCursor: null,
      });
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ antrean })} />);
    await screen.findByText("CV Dua");
    // Satu penanda di kolom NIB desktop dan satu di ringkasan ponsel (TD-1542), keduanya di baris CV Dua.
    const penanda = screen.getAllByText("NIB sudah dipakai perusahaan lain");
    expect(penanda).toHaveLength(2);
    for (const p of penanda) expect(p.closest("tr")?.textContent).toContain("CV Dua");
  });

  test("pengajuan ulang berlabel pada kolom sumber", () => {
    expect(sumber(item({ submission_round: 2 }))).toBe("Pengajuan ulang");
    expect(sumber(item({ origin: "created_by_admin" }))).toBe("Dibuat admin");
    expect(nibTermasking(NIB)).toBe("************0099");
  });
});

describe("panel detail dan dokumen", () => {
  test("NIB/NPWP lengkap hanya setelah dibuka; dokumen hanya setelah diminta, tanpa referrer", async () => {
    const dokumenUrl = vi.fn(() => klienUji().dokumenUrl(ID, "nib"));
    await bukaPanel(klienUji({ dokumenUrl }));
    expect(screen.getByTestId("nib-lengkap").textContent).toContain(NIB);
    expect(screen.getByTestId("npwp-lengkap").textContent).toBe(NPWP);
    expect(document.querySelector("img")).toBeNull();
    expect(dokumenUrl).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*Dokumen NIB/ }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    expect(document.querySelector("img")?.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(document.querySelector("img")?.getAttribute("src")).toBe(URL_DOK);
    expect(dokumenUrl).toHaveBeenCalledWith(ID, "nib");
  });

  test("dokumen non-gambar hanya tautan tab baru tanpa referrer", async () => {
    await bukaPanel(
      klienUji({ dokumenUrl: () => ok({ url: URL_DOK, expires_at: new Date(Date.now() + 60_000).toISOString(), mime_type: "application/pdf", size_bytes: 10 }) }),
    );
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*Bukti kewenangan/ }));
    const a = await screen.findByRole("link", { name: /tab baru/ });
    expect(a.getAttribute("rel")).toContain("noopener");
    expect(a.getAttribute("referrerpolicy")).toBe("no-referrer");
  });

  test("menutup panel membuang NIB/NPWP lengkap dan dokumen dari DOM; tanpa penyimpanan peramban", async () => {
    await bukaPanel(klienUji());
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*Dokumen NIB/ }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    fireEvent.click(screen.getByRole("button", { name: "Tutup" }));
    expect(document.querySelector("img")).toBeNull();
    expect(document.body.textContent).not.toContain(NPWP);
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  test("dokumen dilepas saat URL kedaluwarsa", async () => {
    await bukaPanel(klienUji({ dokumenUrl: () => ok({ url: URL_DOK, expires_at: new Date(Date.now() + 400).toISOString(), mime_type: "image/png", size_bytes: 1 }) }));
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*Dokumen NIB/ }));
    await waitFor(() => { expect(document.querySelector("img")).not.toBeNull(); });
    await waitFor(() => { expect(document.querySelector("img")).toBeNull(); }, { timeout: 3000 });
  });

  test("pengajuan yang sudah diputuskan: tanpa tombol keputusan", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ can_decide: false, status: "active" })) }));
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Tolak" })).toBeNull();
  });
});

describe("keputusan", () => {
  test("negatif: 403 2005 (CSRF/Origin ditolak BFF) saat setujui → pesan muat ulang, bukan tuduhan tanpa sub-peran", async () => {
    await bukaPanel(klienUji({ setujui: () => gagal(403, RC.csrfDitolak) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/Permintaan tidak dapat diverifikasi/)).toBeTruthy();
    expect(screen.queryByText(/tidak memiliki sub-peran Verifikator/)).toBeNull();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });

  test("negatif: 403 2005 saat memuat antrean → bukan layar Tidak ada akses", async () => {
    render(<PanelPerusahaan csrfToken="t" klien={klienUji({ antrean: () => gagal(403, RC.csrfDitolak) })} />);
    expect(await screen.findByText(/Permintaan tidak dapat diverifikasi/)).toBeTruthy();
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
  });

  test("setujui memanggil API dan menyegarkan antrean", async () => {
    const setujui = vi.fn(() => ok({ corporate_client_id: ID, status: "active" as const, submission_round: 1 }));
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    await bukaPanel(klienUji({ setujui, antrean }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/disetujui dan berstatus Aktif/)).toBeTruthy();
    expect(setujui).toHaveBeenCalledWith(ID, VERSI);
    expect(antrean).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId("npwp-lengkap")).toBeNull();
  });

  test("tolak tanpa alasan ditolak di klien; dengan alasan terkirim kode", async () => {
    const tolak = vi.fn(() => ok({ corporate_client_id: ID, status: "rejected" as const, submission_round: 1 }));
    await bukaPanel(klienUji({ tolak }));
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(await screen.findByText("Pilih alasan untuk menolak.")).toBeTruthy();
    expect(tolak).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Alasan penolakan"), { target: { value: "document_invalid" } });
    fireEvent.click(screen.getByRole("button", { name: "Tolak" }));
    expect(await screen.findByText(/Pengajuan ditolak/)).toBeTruthy();
    expect(tolak).toHaveBeenCalledWith(ID, "document_invalid", VERSI);
  });

  test("3114 pengajuan berubah (dokumen diganti atau data dikoreksi HR, CR-036): pesan dan detail dimuat ulang", async () => {
    const detailFn = vi.fn(() => ok(detail()));
    await bukaPanel(klienUji({ detail: detailFn, setujui: () => gagal(409, RC.dokumenBerubah) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/Pengajuan perusahaan berubah sejak Anda membukanya \(dokumen diganti, atau data dikoreksi/)).toBeTruthy();
    expect(detailFn).toHaveBeenCalledTimes(2);
  });

  test("3114: dokumen yang terbuka ditutup, pesan harus membuka ulang, dan keputusan berikutnya memakai versi baru", async () => {
    const versiBaru = "b".repeat(64);
    let panggilan = 0;
    const detailFn = vi.fn(() => ok(detail(++panggilan === 1 ? {} : { documents_version: versiBaru })));
    const setujui = vi.fn((_id: string, versi: string) =>
      versi === VERSI ? gagal(409, RC.dokumenBerubah) : ok({ corporate_client_id: ID, status: "active" as const, submission_round: 1 }),
    );
    await bukaPanel(klienUji({ detail: detailFn, setujui }));
    fireEvent.click(screen.getByRole("button", { name: /Buka\s*Dokumen NIB/ }));
    await waitFor(() => { expect(document.querySelector("img")?.getAttribute("src")).toBe(URL_DOK); });
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/dokumen yang terbuka ditutup; periksa data, buka dokumen kembali/)).toBeTruthy();
    expect(document.querySelector("img")).toBeNull();
    expect(detailFn).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/disetujui dan berstatus Aktif/)).toBeTruthy();
    expect(setujui).toHaveBeenLastCalledWith(ID, versiBaru);
  });

  test("CR-035: detail bertanda menampilkan peringatan; 3116 ditampilkan dengan pesan umum", async () => {
    await bukaPanel(klienUji({ detail: () => ok(detail({ nib_used_by_other_company: true })), setujui: () => gagal(409, RC.nibDipakaiAktif) }));
    expect(screen.getByText(/NIB ini juga tercatat pada perusahaan lain/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/NIB sudah dipakai perusahaan Aktif lain, jadi pengajuan ini tidak dapat disetujui/)).toBeTruthy();
    // Penolakan tetap tersedia.
    expect(screen.getByRole("button", { name: "Tolak" })).toBeTruthy();
  });

  test("CR-035: detail tanpa tanda tidak menampilkan peringatan", async () => {
    await bukaPanel(klienUji());
    expect(screen.queryByText(/NIB ini juga tercatat pada perusahaan lain/)).toBeNull();
  });

  test("3005 keputusan pertama berlaku: pesan, tombol hilang, antrean disegarkan", async () => {
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    await bukaPanel(klienUji({ antrean, setujui: () => gagal(409, RC.konflikStatus) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    expect(await screen.findByText(/sudah diputuskan Verifikator lain/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Setujui" })).toBeNull();
    expect(antrean).toHaveBeenCalledTimes(2);
  });
});

describe("negatif", () => {
  test("403 non-Verifikator: layar tanpa akses, tanpa data", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403), alasan: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    expect(document.body.textContent).not.toContain("PT Sintetis");
  });

  test("503 pada antrean dan galat detail tampil sebagai pesan", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ antrean: () => gagal(503) })} />);
    expect(await screen.findByText("Antrean gagal dimuat")).toBeTruthy();
    cleanup();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ detail: () => gagal(404) })} />);
    fireEvent.click(await screen.findByRole("button", { name: /Buka\s*pengajuan/ }));
    expect(await screen.findByText(/tidak ditemukan/)).toBeTruthy();
  });

  test("NIB/NPWP tidak bocor ke console pada alur sukses maupun galat", async () => {
    await bukaPanel(klienUji({ setujui: () => gagal(409, RC.konflikStatus) }));
    fireEvent.click(screen.getByRole("button", { name: "Setujui" }));
    await screen.findAllByText(/sudah diputuskan/);
    const semua = Object.values(konsol).flatMap((s) => s.mock.calls.flat().map(String)).join(" ");
    expect(semua).not.toContain(NIB);
    expect(semua).not.toContain(NPWP);
  });
});

describe("klien, navigasi, halaman", () => {
  test("galat memilih teks dari kode, bukan dari isi respons", () => {
    const g = galatPerusahaan(409, amplopGalat(RC.konflikStatus, undefined, "<script>x</script>"));
    expect(g.pesan).not.toContain("script");
    expect(g.pesan).toContain("Keputusan pertama");
  });

  test("mutasi membawa X-CSRF-Token, jalur BFF benar, badan setujui/tolak memuat versi dokumen", async () => {
    const dipanggil: { url: string; method: string; csrf: string | null; body: string }[] = [];
    const fetchUji = (async (r: Request) => {
      dipanggil.push({ url: new URL(r.url).pathname, method: r.method, csrf: r.headers.get("x-csrf-token"), body: await r.text() });
      return new Response(JSON.stringify(amplop({ url: "u" })), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) as unknown as typeof fetch;
    const k = buatKlienPerusahaan("tok", { basis: "http://bff.test/bff", fetch: fetchUji });
    await k.setujui(ID, VERSI);
    await k.tolak(ID, "document_invalid", VERSI);
    await k.dokumenUrl(ID, "npwp");
    await k.detail(ID);
    const dasar = `/bff/backoffice/v1/corporate-verifications/${ID}`;
    expect(dipanggil.map((d) => `${d.method} ${d.url}`)).toEqual([
      `POST ${dasar}/approve`,
      `POST ${dasar}/reject`,
      `POST ${dasar}/documents/npwp/download-url`,
      `GET ${dasar}`,
    ]);
    expect(dipanggil.every((d) => d.csrf === "tok")).toBe(true);
    expect(JSON.parse(dipanggil[1]?.body ?? "")).toEqual({ reason_code: "document_invalid", documents_version: VERSI });
    expect(JSON.parse(dipanggil[0]?.body ?? "")).toEqual({ documents_version: VERSI });
  });

  test("galat jaringan menjadi 503 terkendali", async () => {
    const k = buatKlienPerusahaan("t", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("x"))) as unknown as typeof fetch });
    expect(await k.antrean()).toMatchObject({ ok: false, status: 503 });
  });

  test("menu verifikasi perusahaan hanya untuk Verifikator; halaman mengekspor komponen", () => {
    expect(ITEM_NAV.some((i) => i.href === "/verifikasi-perusahaan")).toBe(true);
    expect(menuUntuk(["Verifikator"]).some((i) => i.href === "/verifikasi-perusahaan")).toBe(true);
    expect(menuUntuk(["Konten"]).some((i) => i.href === "/verifikasi-perusahaan")).toBe(false);
    expect(typeof halaman.default).toBe("function");
  });
});

describe("Buat perusahaan (US-1903)", () => {
  const ISIAN = {
    "Nama badan usaha": "PT Contoh Sintetis",
    NIB: "9120000000123",
    NPWP: "0123456789012990",
    "Alamat kantor": "Jl. Contoh No. 1, Jakarta",
    "Telepon kantor": "021-0000000",
    "Email HR pertama": "hr.pertama@perusahaan.example",
  };
  const LABEL_BERKAS = ["Dokumen NIB", "Dokumen NPWP", "Bukti kewenangan HR pertama"] as const;
  const berkasUji = (nama: string, type = "image/png", ukuran = 64) => new File([new Uint8Array(ukuran)], nama, { type });
  const deskripsi = (el: HTMLElement) =>
    (el.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .map((i) => document.getElementById(i)?.textContent ?? "")
      .join(" ");

  async function isiForm(isian: Record<string, string> = ISIAN, berkas: readonly string[] = LABEL_BERKAS) {
    fireEvent.click(await screen.findByRole("button", { name: "Buat perusahaan" }));
    for (const [label, nilai] of Object.entries(isian)) {
      fireEvent.change(await screen.findByLabelText(label), { target: { value: nilai } });
    }
    for (const label of berkas) {
      fireEvent.change(await screen.findByLabelText(label), { target: { files: [berkasUji(`${label}.png`)] } });
    }
  }
  const kirim = () => {
    const submit = screen.getAllByRole("button", { name: "Buat perusahaan" }).find((b) => b.getAttribute("type") === "submit");
    if (submit === undefined) throw new Error("tombol submit tidak ada");
    fireEvent.click(submit);
  };

  test("sukses 201: isian dan ketiga berkas dikirim, pesan Aktif + undangan diproses, formulir tertutup, antrean dimuat ulang, tanpa data sensitif di layar", async () => {
    const buat = vi.fn(() => ok({ corporate_client_id: ID, status: "active", corporate_member_id: ID, hr_account_id: ID, hr_invitation: "processing" }));
    const antrean = vi.fn(() => ok({ items: [item()], hasMore: false, nextCursor: null }));
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat, antrean })} />);
    await isiForm();
    kirim();
    expect(await screen.findByText(/Perusahaan dibuat dan berstatus Aktif/)).toBeTruthy();
    const [isianDikirim, berkasDikirim] = (buat.mock.calls[0] ?? []) as unknown as [Record<string, string>, Record<string, File>];
    expect(isianDikirim).toMatchObject({ nib: ISIAN.NIB, hr_email: ISIAN["Email HR pertama"] });
    expect(Object.fromEntries(Object.entries(berkasDikirim).map(([k, f]) => [k, f.name]))).toEqual({
      nib: "Dokumen NIB.png",
      npwp: "Dokumen NPWP.png",
      authority_proof: "Bukti kewenangan HR pertama.png",
    });
    expect(antrean).toHaveBeenCalledTimes(2);
    expect(screen.queryByLabelText("NIB")).toBeNull();
    expect(document.body.textContent).not.toContain(ISIAN.NIB);
    expect(document.body.textContent).not.toContain(ISIAN["Email HR pertama"]);
  });

  test("dokumen perusahaan (US-1903 AC1, TD-633): tiga kontrol unggah berlabel dengan jenis berkas yang diterima, tanpa catatan 'menyusul'; aktivasi memakai nomor WhatsApp, bukan TOTP (ADR-032)", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji()} />);
    await isiForm({}, []);
    for (const label of LABEL_BERKAS) {
      const el = screen.getByLabelText<HTMLInputElement>(label);
      expect(el.type).toBe("file");
      expect(el.accept).toContain("application/pdf");
    }
    expect(screen.getByRole("group", { name: "Dokumen perusahaan" })).toBeTruthy();
    expect(screen.queryByTestId("dokumen-menyusul")).toBeNull();
    expect(document.body.textContent).not.toMatch(/menyusul/);
    expect(deskripsi(screen.getByLabelText("Bukti kewenangan HR pertama"))).toContain("Surat kuasa atau surat penugasan");
    expect(deskripsi(screen.getByLabelText("Email HR pertama"))).toContain("nomor WhatsApp");
    expect(document.body.textContent).not.toContain("TOTP");
  });

  test("validasi klien: isian salah dan berkas kurang → galat per kolom dan per berkas terhubung aria-describedby; API tidak dipanggil", async () => {
    const buat = vi.fn();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat })} />);
    await isiForm({ "Email HR pertama": "bukan-email", NIB: "12 34", NPWP: "012345678901234" }, ["Dokumen NIB"]);
    fireEvent.change(screen.getByLabelText("Dokumen NPWP"), { target: { files: [berkasUji("npwp.html", "text/html")] } });
    kirim();
    const nib = await screen.findByLabelText("NIB");
    await waitFor(() => { expect(nib.getAttribute("aria-invalid")).toBe("true"); });
    expect(deskripsi(nib)).toContain("tepat 13 angka");
    expect(deskripsi(screen.getByLabelText("NPWP"))).toContain("tepat 16 angka");
    expect(deskripsi(screen.getByLabelText("Email HR pertama"))).toContain("email yang valid");
    expect(deskripsi(screen.getByLabelText("Nama badan usaha"))).toContain("wajib diisi");
    expect(screen.getByLabelText("Dokumen NIB").getAttribute("aria-invalid")).toBeNull();
    expect(deskripsi(screen.getByLabelText("Dokumen NPWP"))).toContain("Jenis berkas tidak didukung");
    expect(deskripsi(screen.getByLabelText("Bukti kewenangan HR pertama"))).toContain("wajib dilampirkan");
    expect(buat).not.toHaveBeenCalled();
  });

  test("422 server dengan galat berkas (slot kedaluwarsa) → galat pada berkas itu; 422 tanpa rincian → alert", async () => {
    const galatBerkas = Promise.resolve({
      ...galatPerusahaan(422, amplopGalat(RC.dataTidakValid)),
      isian: { "documents.npwp": "Berkas tidak ditemukan atau waktu unggah habis. Unggah lagi" },
    });
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => galatBerkas })} />);
    await isiForm();
    kirim();
    await waitFor(() => { expect(screen.getByLabelText("Dokumen NPWP").getAttribute("aria-invalid")).toBe("true"); });
    expect(deskripsi(screen.getByLabelText("Dokumen NPWP"))).toContain("waktu unggah habis");
    expect(screen.queryByRole("alert")).toBeNull();
    cleanup();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(422, RC.dataTidakValid) })} />);
    await isiForm();
    kirim();
    expect((await screen.findByRole("alert")).textContent).toContain("Isian tidak valid");
  });

  test("409 3110 → galat pada NIB; 3111 → galat pada email HR; formulir tetap terbuka dengan isian", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(409, RC.nibTerdaftar) })} />);
    await isiForm();
    kirim();
    await waitFor(() => { expect(screen.getByLabelText("NIB").getAttribute("aria-invalid")).toBe("true"); });
    expect(deskripsi(screen.getByLabelText("NIB"))).toContain("NIB sudah terdaftar");
    expect(screen.getByLabelText<HTMLInputElement>("NIB").value).toBe(ISIAN.NIB);
    expect(screen.queryByText(/Perusahaan dibuat/)).toBeNull();
    cleanup();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(409, RC.emailHrDipakai) })} />);
    await isiForm();
    kirim();
    await waitFor(() => { expect(screen.getByLabelText("Email HR pertama").getAttribute("aria-invalid")).toBe("true"); });
    expect(deskripsi(screen.getByLabelText("Email HR pertama"))).toContain("Email HR sudah dipakai");
    expect(screen.getByLabelText("NIB").getAttribute("aria-invalid")).toBeNull();
  });

  test("415 berkas ditolak isinya → alert berkas; 403 2005 → pesan muat ulang, bukan layar tanpa akses", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(415) })} />);
    await isiForm();
    kirim();
    expect((await screen.findByRole("alert")).textContent).toContain("Berkas tidak dapat diterima");
    cleanup();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(403, RC.csrfDitolak) })} />);
    await isiForm();
    kirim();
    expect((await screen.findByRole("alert")).textContent).toContain("Permintaan tidak dapat diverifikasi");
    expect(screen.queryByText("Tidak ada akses")).toBeNull();
    expect(screen.getByLabelText("NIB")).toBeTruthy();
  });

  test("negatif: 403 non-Verifikator saat membuat → layar tanpa akses, tanpa data dan tanpa formulir", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(403) })} />);
    await isiForm();
    kirim();
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByLabelText("NIB")).toBeNull();
    expect(screen.queryByRole("table")).toBeNull();
    expect(document.body.textContent).not.toContain(ISIAN.NIB);
    expect(document.body.textContent).not.toContain("PT Sintetis Sejahtera");
  });

  test("tidak ada NIB, NPWP, atau email di console pada galat", async () => {
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat: () => gagal(409, RC.nibTerdaftar) })} />);
    await isiForm();
    kirim();
    await waitFor(() => { expect(screen.getByLabelText("NIB").getAttribute("aria-invalid")).toBe("true"); });
    for (const s of Object.values(konsol)) {
      const teks = JSON.stringify(s.mock.calls);
      for (const rahasia of [ISIAN.NIB, ISIAN.NPWP, ISIAN["Email HR pertama"]]) expect(teks).not.toContain(rahasia);
    }
  });

  test("Batal menutup formulir tanpa memanggil API", async () => {
    const buat = vi.fn();
    render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ buat })} />);
    await isiForm();
    fireEvent.click(screen.getByRole("button", { name: "Batal" }));
    expect(screen.queryByLabelText("NIB")).toBeNull();
    expect(buat).not.toHaveBeenCalled();
  });

  describe("klien buat()", () => {
    const SLOT = ["0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a01", "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a02", "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a03"];
    const berkas = { nib: berkasUji("nib.png"), npwp: berkasUji("npwp.pdf", "application/pdf"), authority_proof: berkasUji("kuasa.jpg", "image/jpeg") };
    const isian = { legal_name: " PT X ", nib: " 9120000000123 ", npwp: "0123456789012345", office_address: "a", office_phone: "3", hr_email: " hr@perusahaan.example " };

    function siapkan(o: { statusBuat?: number; statusUnggah?: number; badanBuat?: unknown } = {}) {
      const bff: { url: string; method: string; csrf: string | null; body: string }[] = [];
      const unggah: { url: string; init: RequestInit | undefined }[] = [];
      let n = 0;
      const fetchUji = (async (r: Request) => {
        const url = new URL(r.url).pathname;
        bff.push({ url, method: r.method, csrf: r.headers.get("x-csrf-token"), body: await r.text() });
        if (url.endsWith("/corporate-client-document-upload-slots")) {
          const id = SLOT[n] ?? "";
          n += 1;
          return new Response(
            JSON.stringify(
              amplop({ upload_slot_id: id, expires_at: "2027-03-01T01:00:00Z", method: "post", url: `https://neo.example.test/u/${id}?X-Sig=rahasia`, fields: [{ name: "key", value: id }], headers: [] }),
            ),
            { status: 201, headers: { "content-type": "application/json" } },
          );
        }
        const status = o.statusBuat ?? 201;
        const badan =
          o.badanBuat ??
          (status === 201 ? amplop({ corporate_client_id: ID, status: "active", corporate_member_id: ID, hr_account_id: ID, hr_invitation: "processing" }) : amplopGalat(RC.emailHrDipakai, undefined, "<b>x</b> hr@perusahaan.example"));
        return new Response(JSON.stringify(badan), { status, headers: { "content-type": "application/json" } });
      }) as unknown as typeof fetch;
      const fetchUnggah = ((url: string, init?: RequestInit) => {
        unggah.push({ url, init });
        return Promise.resolve(new Response(null, { status: o.statusUnggah ?? 204 }));
      }) as unknown as typeof fetch;
      const k = buatKlienPerusahaan("tok", { basis: "http://bff.test/bff", fetch: fetchUji, fetchUnggah });
      return { k, bff, unggah };
    }

    test("tiga slot (jenis dan ukuran berkas), unggah langsung tanpa kredensial, lalu POST corporate-clients dengan badan terpangkas dan ketiga ID slot", async () => {
      const { k, bff, unggah } = siapkan();
      const h = await k.buat(isian, berkas);
      expect(h).toMatchObject({ ok: true, data: { hr_invitation: "processing" } });
      expect(bff.map((b) => b.url)).toEqual([
        "/bff/backoffice/v1/corporate-client-document-upload-slots",
        "/bff/backoffice/v1/corporate-client-document-upload-slots",
        "/bff/backoffice/v1/corporate-client-document-upload-slots",
        "/bff/backoffice/v1/corporate-clients",
      ]);
      expect(bff.every((b) => b.method === "POST" && b.csrf === "tok")).toBe(true);
      expect(JSON.parse(bff[1]?.body ?? "")).toEqual({ content_type: "application/pdf", size_bytes: 64 });
      expect(unggah).toHaveLength(3);
      for (const u of unggah) {
        expect(u.init).toMatchObject({ method: "POST", credentials: "omit", referrerPolicy: "no-referrer" });
        expect(u.init?.body).toBeInstanceOf(FormData);
      }
      expect(JSON.parse(bff[3]?.body ?? "")).toEqual({
        legal_name: "PT X",
        nib: "9120000000123",
        npwp: "0123456789012345",
        office_address: "a",
        office_phone: "3",
        hr_email: "hr@perusahaan.example",
        documents: { nib: SLOT[0], npwp: SLOT[1], authority_proof: SLOT[2] },
      });
    });

    test("409 ke pesan dari kode tanpa menggemakan email; 422 membawa pesan per isian; unggah ditolak storage → status 0 tanpa membuat perusahaan", async () => {
      const a = siapkan({ statusBuat: 409 });
      const g = await a.k.buat(isian, berkas);
      expect(g).toMatchObject({ ok: false, status: 409, kode: RC.emailHrDipakai });
      expect(JSON.stringify(g)).not.toContain("hr@perusahaan.example");
      const b = siapkan({
        statusBuat: 422,
        badanBuat: amplopGalat(RC.dataTidakValid, [{ field: "documents.nib", message: "Berkas tidak ditemukan atau waktu unggah habis. Unggah lagi", code: "not_found" }]),
      });
      const g2 = await b.k.buat(isian, berkas);
      expect(g2).toMatchObject({ ok: false, status: 422, isian: { "documents.nib": "Berkas tidak ditemukan atau waktu unggah habis. Unggah lagi" } });
      const c = siapkan({ statusUnggah: 403 });
      const g3 = await c.k.buat(isian, berkas);
      expect(g3).toMatchObject({ ok: false, status: 0 });
      expect(c.bff.some((x) => x.url.endsWith("/corporate-clients"))).toBe(false);
      expect(JSON.stringify(g3)).not.toContain("X-Sig");
    });
  });
});

// trace: TD-2501 (panel detail di bawah tabel di ponsel: digulir ke layar dan fokus ke judul)
describe("panel detail di ponsel", () => {
  test("Buka di ponsel: panel Detail perusahaan digulir ke layar dan fokus pindah ke nama perusahaan", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      await bukaPanel(klienUji());
      const panel = screen.getByRole("region", { name: "Detail perusahaan" });
      expect(gulir).toHaveBeenCalledTimes(1);
      expect(gulir.mock.contexts[0]).toBe(panel);
      expect(document.activeElement).toBe(screen.getByRole("heading", { level: 2, name: "PT Sintetis Sejahtera" }));
    } finally {
      pulihkan();
    }
  });

  test("negatif: detail gagal dimuat di ponsel: panel tetap digulir dan menerima fokus agar galatnya terbaca", async () => {
    const { gulir, pulihkan } = pasangLayar({ ponsel: true });
    try {
      render(<PanelPerusahaan csrfToken="csrf" klien={klienUji({ detail: () => gagal(500) })} />);
      fireEvent.click(await screen.findByRole("button", { name: /Buka\s*pengajuan/ }));
      const panel = await screen.findByRole("region", { name: "Detail perusahaan" });
      await waitFor(() => { expect(gulir).toHaveBeenCalledTimes(1); });
      expect(document.activeElement).toBe(panel);
    } finally {
      pulihkan();
    }
  });
});
