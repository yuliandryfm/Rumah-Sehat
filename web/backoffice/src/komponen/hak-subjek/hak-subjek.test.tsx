import { RC } from "@rs/api-client";
import { amplopGalat } from "@rs/api-client/testing";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import * as halamanAntrean from "../../app/(terautentikasi)/hak-subjek/page.tsx";
import * as halamanDetail from "../../app/(terautentikasi)/hak-subjek/[id]/page.tsx";
import { buatKlienHakSubjek, galat, type KlienHakSubjek } from "../../lib/hak-subjek/klien.ts";
import {
  alasanCabutUntuk,
  bolehSelesai,
  formatSisa,
  formatWib,
  membatasi,
  nomorSah,
  periksaBukti,
  type DetailPermintaan as Detail,
  type ItemPermintaan,
} from "../../lib/hak-subjek/model.ts";
import { AntreanHakSubjek } from "./AntreanHakSubjek.tsx";
import { DetailHakSubjek } from "./DetailHakSubjek.tsx";
import { periksaTabelRingkas } from "../tabel-ringkas-uji.ts";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const KETERANGAN = "Mohon perbaiki alamat domisili saya (data sintetis)";

const item = (o: Partial<ItemPermintaan> = {}): ItemPermintaan => ({
  request_id: ID,
  request_number: "DS-270301-B7R1KC",
  request_type: "rectification",
  patient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
  care_recipient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
  status: "received",
  created_at: "2027-03-01T03:00:00Z",
  due_at: "2027-03-04T03:00:00Z",
  status_changed_at: "2027-03-01T03:00:00Z",
  urgency: "on_track",
  seconds_remaining: 72 * 3600,
  ...o,
});

const detail = (o: Partial<Detail> = {}): Detail => ({
  ...item(),
  reauthenticated_at: "2027-03-01T02:59:30Z",
  subject_is_account_owner: true,
  detail: KETERANGAN,
  stages: [{ status: "received", reason_code: null, actor_type: "patient", changed_at: "2027-03-01T03:00:00Z" }],
  response: null,
  evidence_attached: false,
  processing_status: "normal",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });
const gagal = (status: number, badan: unknown = {}) => Promise.resolve(galat(status, badan));
const berubah = (status: "in_progress" | "completed" | "rejected") => ok({ request_id: ID, status, changed_at: "2027-03-01T04:00:00Z" });

function klienUji(o: Partial<KlienHakSubjek> = {}): KlienHakSubjek {
  return {
    antrean: () => ok({ items: [item()], hasMore: false, nextCursor: null }),
    angka: () => ok({ received: 3, in_progress: 2, urgent: 1, overdue: 0, as_of: "2027-03-01T03:00:00Z" }),
    detail: () => ok(detail()),
    mulai: () => berubah("in_progress"),
    putuskan: () => berubah("completed"),
    cabutPembatasan: () => ok({ request_id: ID, processing_status: "normal" as const, changed_at: "2027-03-02T04:00:00Z" }),
    bukaBukti: () => ok({ url: "https://storage.test/bukti" }),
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
});

describe("antrean (US-1603 AC1, AC2)", () => {
  // trace: TD-1542 (antrean hak subjek di ponsel 390 px: Nomor, Status, Buka tetap; sisa waktu paling atas di ringkasan)
  test("menampilkan nomor, jenis, status, sisa waktu, batas WIB, dan angka antrean; keterangan pemohon tidak ada di daftar", async () => {
    render(<AntreanHakSubjek csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("DS-270301-B7R1KC")).toBeTruthy();
    const tabel = screen.getByRole("table");
    // Jenis, sisa waktu, dan batas di kolom desktop dan di ringkasan ponsel (TD-1542); hanya satu yang terlihat per ukuran layar.
    expect(within(tabel).getAllByText("Perbaikan")).toHaveLength(2);
    expect(within(tabel).getByText("Diterima")).toBeTruthy();
    expect(within(tabel).getAllByText("Sisa 3 hari")).toHaveLength(2);
    expect(within(tabel).getAllByText("4 Mar 2027, 10.00 WIB")).toHaveLength(2);
    periksaTabelRingkas(tabel, {
      tetap: ["Nomor", "Status", "Aksi"],
      sembunyi: ["Jenis", "Sisa waktu", "Batas waktu (WIB)", "Diajukan (WIB)"],
      label: ["Sisa waktu", "Jenis", "Batas waktu", "Diajukan"],
    });
    expect(screen.getByRole("link", { name: /Buka/ }).getAttribute("href")).toBe(`/hak-subjek/${ID}`);
    expect(await screen.findByText("Mendesak")).toBeTruthy();
    expect(document.body.textContent).not.toContain("domisili");
  });

  test("baris mendesak dan lewat batas diberi tanda selain warna", async () => {
    const klien = klienUji({
      antrean: () =>
        ok({
          items: [
            item({ request_id: "a", request_number: "DS-270301-AAAAAA", urgency: "overdue", seconds_remaining: -3600 }),
            item({ request_id: "b", request_number: "DS-270301-BBBBBB", urgency: "urgent", seconds_remaining: 10 * 3600 }),
          ],
          hasMore: false,
          nextCursor: null,
        }),
    });
    render(<AntreanHakSubjek csrfToken="csrf" klien={klien} />);
    const tabel = await screen.findByRole("table");
    expect(within(tabel).getAllByText("Lewat 1 jam")).toHaveLength(2);
    expect(within(tabel).getAllByText("Lewat batas")).toHaveLength(2);
    expect(within(tabel).getAllByText("Sisa 10 jam")).toHaveLength(2);
    expect(within(tabel).getAllByText("Mendesak")).toHaveLength(2);
    // Di ponsel tanda batas tampil di butir pertama ringkasan, di atas jenis dan tanggal (TD-1542).
    const [lewat] = [...tabel.querySelectorAll("tbody tr")];
    expect(lewat?.querySelector(".rs-ringkas-ponsel > div:first-child")?.textContent).toMatch(/^Sisa waktuLewat 1 jam.*Lewat batas$/);
  });

  test("ubin Mendesak menyaring antrean; tanda batas dimatikan untuk status Selesai; nomor divalidasi sebelum dicari", async () => {
    const dasar = klienUji();
    const antrean = vi.fn((s: Parameters<KlienHakSubjek["antrean"]>[0], c?: string) => dasar.antrean(s, c));
    render(<AntreanHakSubjek csrfToken="csrf" klien={klienUji({ antrean })} />);
    await screen.findByText("DS-270301-B7R1KC");
    expect(antrean).toHaveBeenLastCalledWith({ status: "open" }, undefined);
    const ubin = screen.getAllByRole("button", { name: "Tampilkan" });
    const ubinMendesak = ubin[2];
    expect(ubinMendesak).toBeDefined();
    if (ubinMendesak !== undefined) fireEvent.click(ubinMendesak);
    await waitFor(() => {
      expect(antrean).toHaveBeenLastCalledWith({ status: "open", urgency: "urgent" }, undefined);
    });
    fireEvent.change(screen.getByLabelText("Status"), { target: { value: "completed" } });
    await waitFor(() => {
      expect(antrean).toHaveBeenLastCalledWith({ status: "completed" }, undefined);
    });
    expect(screen.getByLabelText<HTMLSelectElement>("Batas waktu").disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Nomor permintaan"), { target: { value: "DS-1" } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    expect(await screen.findByText(/berformat DS-YYMMDD-XXXXXX/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Nomor permintaan"), { target: { value: " ds-270301-b7r1kc " } });
    fireEvent.click(screen.getByRole("button", { name: "Cari" }));
    await waitFor(() => {
      expect(antrean).toHaveBeenLastCalledWith({ status: "completed", requestNumber: "DS-270301-B7R1KC" }, undefined);
    });
  });

  test("403 tanpa sub-peran Petugas PDP: layar tanpa akses tanpa data", async () => {
    render(<AntreanHakSubjek csrfToken="csrf" klien={klienUji({ antrean: () => gagal(403) })} />);
    expect(await screen.findByText("Tidak ada akses")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});

describe("detail dan keputusan (US-1603 AC3, AC7)", () => {
  test("menampilkan keterangan pemohon, verifikasi autentikasi ulang, subjek, dan riwayat; Diterima hanya menawarkan Mulai proses", async () => {
    const mulai = vi.fn(() => berubah("in_progress"));
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ mulai })} />);
    expect(await screen.findByText(KETERANGAN)).toBeTruthy();
    expect(screen.getByText(/Masuk ulang dengan password 1 Mar 2027, 09.59 WIB/)).toBeTruthy();
    expect(screen.getByText("Pemilik akun")).toBeTruthy();
    expect(screen.queryByText("Keputusan dan tanggapan")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Mulai proses" }));
    await waitFor(() => {
      expect(mulai).toHaveBeenCalledWith(ID);
    });
    expect(await screen.findByText(/berstatus Diproses/)).toBeTruthy();
  });

  test("tolak wajib alasan dan tanggapan, lalu dikonfirmasi sebelum dikirim", async () => {
    const putuskan = vi.fn(() => berubah("rejected"));
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: () => ok(detail({ status: "in_progress" })), putuskan })} />);
    await screen.findByText("Keputusan dan tanggapan");
    fireEvent.click(screen.getByRole("radio", { name: "Tolak" }));
    fireEvent.click(screen.getByRole("button", { name: "Tolak dan kirim tanggapan" }));
    expect(await screen.findByText("Pilih alasan penolakan.")).toBeTruthy();
    expect(screen.getByText("Tanggapan kepada pasien wajib diisi.")).toBeTruthy();
    expect(putuskan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText("Alasan penolakan"), { target: { value: "duplicate_request" } });
    fireEvent.change(screen.getByLabelText("Tanggapan kepada pasien"), { target: { value: "Permintaan sama dengan DS-270228-AAAAAA." } });
    fireEvent.click(screen.getByRole("button", { name: "Tolak dan kirim tanggapan" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/tidak dapat diubah/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Tolak permintaan" }));
    await waitFor(() => {
      expect(putuskan).toHaveBeenCalledWith(ID, {
        hasil: "rejected",
        alasan: "duplicate_request",
        tanggapan: "Permintaan sama dengan DS-270228-AAAAAA.",
      });
    });
    expect(await screen.findByText(/Permintaan Ditolak/)).toBeTruthy();
  });

  test("penghapusan tidak dapat dinyatakan Selesai dan menampilkan catatannya; tanda lewat batas tampil", async () => {
    render(
      <DetailHakSubjek
        csrfToken="csrf"
        requestId={ID}
        klien={klienUji({
          detail: () => ok(detail({ status: "in_progress", request_type: "erasure", urgency: "overdue", seconds_remaining: -7200 })),
        })}
      />,
    );
    await screen.findByText("Keputusan dan tanggapan");
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "Selesai" }).disabled).toBe(true);
    expect(screen.getByText(/belum dapat dinyatakan Selesai/)).toBeTruthy();
    expect(screen.getByText(/Batas waktu sudah lewat 2 jam/)).toBeTruthy();
  });

  test("409 dari server: pesan status berubah dan detail dimuat ulang", async () => {
    const detailFn = vi.fn(() => ok(detail({ status: "in_progress" })));
    render(
      <DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: detailFn, putuskan: () => gagal(409, amplopGalat(RC.konflikStatus)) })} />,
    );
    await screen.findByText("Keputusan dan tanggapan");
    fireEvent.click(screen.getByRole("radio", { name: "Selesai" }));
    fireEvent.change(screen.getByLabelText("Tanggapan kepada pasien"), { target: { value: "Selesai." } });
    fireEvent.click(screen.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Selesaikan permintaan" }));
    expect(await screen.findByText(/baru saja berubah/)).toBeTruthy();
    expect(detailFn).toHaveBeenCalledTimes(2);
  });

  test("permintaan yang sudah diputuskan menampilkan tanggapan tanpa formulir", async () => {
    render(
      <DetailHakSubjek
        csrfToken="csrf"
        requestId={ID}
        klien={klienUji({
          detail: () =>
            ok(
              detail({
                status: "completed",
                urgency: "closed",
                seconds_remaining: null,
                response: { text: "Alamat Anda sudah kami perbaiki.", responded_at: "2027-03-02T03:00:00Z" },
              }),
            ),
        })}
      />,
    );
    expect(await screen.findByText("Alamat Anda sudah kami perbaiki.")).toBeTruthy();
    expect(screen.queryByText("Keputusan dan tanggapan")).toBeNull();
    expect(screen.queryByRole("button", { name: "Mulai proses" })).toBeNull();
  });
});

describe("bukti pengerjaan (US-1603 AC7)", () => {
  const sedang = () => ok(detail({ status: "in_progress", request_type: "information" }));
  const pdf = () => new File(["%PDF-1.7 sintetis"], "bukti.pdf", { type: "application/pdf" });

  test("bukti opsional ikut keputusan dan disebut di konfirmasi; pilihan dikosongkan setelah terkirim", async () => {
    const putuskan = vi.fn(() => berubah("completed"));
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: sedang, putuskan })} />);
    await screen.findByText("Keputusan dan tanggapan");
    expect(screen.getByText(/tidak dikirim ke pasien/)).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: /Selesai/ }));
    fireEvent.change(screen.getByLabelText("Tanggapan kepada pasien"), { target: { value: "Informasi sudah kami kirim lewat surat." } });
    const berkas = pdf();
    fireEvent.change(screen.getByLabelText("Berkas bukti pengerjaan (opsional)"), { target: { files: [berkas] } });
    fireEvent.click(screen.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/Berkas bukti pengerjaan ikut diunggah/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Selesaikan permintaan" }));
    await waitFor(() => {
      expect(putuskan).toHaveBeenCalledWith(ID, { hasil: "completed", tanggapan: "Informasi sudah kami kirim lewat surat.", bukti: berkas });
    });
    expect(await screen.findByText(/Permintaan Selesai/)).toBeTruthy();
  });

  test("berkas yang pasti ditolak tidak dikirim; galat slot dari API tampil di isian bukti", async () => {
    const putuskan = vi.fn(() =>
      gagal(422, { metadata: { rc: "1001", errors: [{ field: "evidence_upload_slot_id", code: "not_found", message: "x" }] } }),
    );
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: sedang, putuskan })} />);
    await screen.findByText("Keputusan dan tanggapan");
    fireEvent.click(screen.getByRole("radio", { name: /Selesai/ }));
    fireEvent.change(screen.getByLabelText("Tanggapan kepada pasien"), { target: { value: "Selesai." } });
    const isianBukti = screen.getByLabelText("Berkas bukti pengerjaan (opsional)");
    fireEvent.change(isianBukti, { target: { files: [new File(["teks"], "catatan.txt", { type: "text/plain" })] } });
    fireEvent.click(screen.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }));
    expect(await screen.findByText("Berkas bukti harus PDF, JPG, atau PNG.")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(putuskan).not.toHaveBeenCalled();
    fireEvent.change(isianBukti, { target: { files: [pdf()] } });
    expect(screen.queryByText("Berkas bukti harus PDF, JPG, atau PNG.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Selesaikan permintaan" }));
    expect((await screen.findAllByText(/belum terunggah atau sudah kedaluwarsa/)).length).toBeGreaterThan(0);
    expect(isianBukti.getAttribute("aria-invalid")).toBe("true");
  });

  test("permintaan yang diputuskan: bukti dibuka lewat URL berumur pendek, atau dinyatakan tidak ada", async () => {
    const bukaUrl = vi.fn();
    const bukaBukti = vi.fn(() => ok({ url: "https://storage.test/bukti-sintetis" }));
    const diputuskan = (evidence_attached: boolean) =>
      ok(
        detail({
          status: "completed",
          urgency: "closed",
          seconds_remaining: null,
          response: { text: "Sudah kami tanggapi.", responded_at: "2027-03-02T03:00:00Z" },
          evidence_attached,
        }),
      );
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} bukaUrl={bukaUrl} klien={klienUji({ detail: () => diputuskan(true), bukaBukti })} />);
    const panel = await screen.findByRole("region", { name: "Bukti pengerjaan" });
    expect(within(panel).getByText(/tidak tampil ke pasien/)).toBeTruthy();
    fireEvent.click(within(panel).getByRole("button", { name: "Buka bukti" }));
    await waitFor(() => {
      expect(bukaUrl).toHaveBeenCalledWith("https://storage.test/bukti-sintetis");
    });
    expect(bukaBukti).toHaveBeenCalledWith(ID);
    cleanup();
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: () => diputuskan(false) })} />);
    const kosong = await screen.findByRole("region", { name: "Bukti pengerjaan" });
    expect(within(kosong).getByText("Tidak ada berkas bukti yang dilampirkan.")).toBeTruthy();
    expect(within(kosong).queryByRole("button")).toBeNull();
  });

  test("klien: slot, unggah langsung tanpa cookie, lalu keputusan dengan ID slot; unggah gagal = keputusan tidak dikirim", async () => {
    const dipanggil: Request[] = [];
    const balas = (data: unknown, status = 200) =>
      Promise.resolve(new Response(JSON.stringify({ metadata: { rc: "0000" }, data }), { status, headers: { "content-type": "application/json" } }));
    const fetchUji = (r: Request) => {
      dipanggil.push(r);
      if (r.url.endsWith("/data-subject-request-evidence-upload-slots")) {
        return balas(
          { upload_slot_id: "slot-1", expires_at: "2027-03-01T03:10:00Z", method: "post", url: "https://storage.test/up", fields: [{ name: "key", value: "k" }], headers: [] },
          201,
        );
      }
      return balas({ request_id: ID, status: "completed", changed_at: "2027-03-01T04:00:00Z" });
    };
    const unggah = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>(() => Promise.resolve(new Response(null, { status: 204 })));
    const k = buatKlienHakSubjek("token-csrf", {
      basis: "http://bff.test/bff",
      fetch: fetchUji as unknown as typeof fetch,
      fetchUnggah: unggah as unknown as typeof fetch,
    });
    const berkas = pdf();
    const h = await k.putuskan(ID, { hasil: "completed", tanggapan: "Selesai.", bukti: berkas });
    expect(h.ok).toBe(true);
    expect(dipanggil[0]?.url).toBe("http://bff.test/bff/backoffice/v1/data-subject-request-evidence-upload-slots");
    expect(await dipanggil[0]?.text()).toBe(JSON.stringify({ content_type: "application/pdf", size_bytes: berkas.size }));
    expect(unggah).toHaveBeenCalledTimes(1);
    const [url, init] = unggah.mock.calls[0] ?? [];
    expect(url).toBe("https://storage.test/up");
    expect(init?.credentials).toBe("omit");
    expect(await dipanggil[1]?.text()).toBe(JSON.stringify({ outcome: "completed", response: "Selesai.", evidence_upload_slot_id: "slot-1" }));

    dipanggil.length = 0;
    const gagalUnggah = buatKlienHakSubjek("t", {
      basis: "http://bff.test/bff",
      fetch: fetchUji as unknown as typeof fetch,
      fetchUnggah: (() => Promise.resolve(new Response(null, { status: 403 }))) as unknown as typeof fetch,
    });
    const g = await gagalUnggah.putuskan(ID, { hasil: "completed", tanggapan: "Selesai.", bukti: pdf() });
    expect(g.ok).toBe(false);
    if (!g.ok) expect(g.isian["evidence_upload_slot_id"]).toMatch(/gagal diunggah/);
    expect(dipanggil.map((r) => r.url)).toEqual(["http://bff.test/bff/backoffice/v1/data-subject-request-evidence-upload-slots"]);

    await k.bukaBukti(ID);
    expect(dipanggil.at(-1)?.url).toBe(`http://bff.test/bff/backoffice/v1/data-subject-requests/${ID}/evidence-download-url`);
    expect(dipanggil.at(-1)?.method).toBe("POST");
  });

  // trace: bo35 (galat server slot bukti tidak ditaruh di isian bukti sebagai teks; hanya penolakan berkas)
  test.each([
    [401, RC.belumLogin, false],
    [403, RC.tidakDiizinkan, false],
    [500, null, false],
    [503, null, false],
    [413, null, true],
    [415, null, true],
  ] as const)("klien: slot bukti gagal %s: pesan di isian bukti = %s", async (status, kode, diIsian) => {
    const fetchUji = () =>
      Promise.resolve(new Response(JSON.stringify(kode === null ? {} : amplopGalat(kode)), { status, headers: { "content-type": "application/json" } }));
    const k = buatKlienHakSubjek("t", { basis: "http://bff.test/bff", fetch: fetchUji as unknown as typeof fetch });
    const g = await k.putuskan(ID, { hasil: "completed", tanggapan: "Selesai.", bukti: pdf() });
    expect(g.ok).toBe(false);
    if (!g.ok) {
      expect(g.status).toBe(status);
      expect(g.isian["evidence_upload_slot_id"] !== undefined).toBe(diIsian);
    }
  });

  test("pemeriksaan awal berkas: jenis, kosong, dan batas foto 5 MB / PDF 10 MB", () => {
    expect(periksaBukti({ type: "application/pdf", size: 10 * 1024 * 1024 })).toBeNull();
    expect(periksaBukti({ type: "application/pdf", size: 10 * 1024 * 1024 + 1 })).toBe("PDF paling besar 10 MB.");
    expect(periksaBukti({ type: "image/png", size: 5 * 1024 * 1024 + 1 })).toBe("Foto paling besar 5 MB.");
    expect(periksaBukti({ type: "image/jpeg", size: 1 })).toBeNull();
    expect(periksaBukti({ type: "image/gif", size: 1 })).toMatch(/PDF, JPG, atau PNG/);
    expect(periksaBukti({ type: "image/png", size: 0 })).toMatch(/kosong/);
  });
});

describe("pembatasan pemrosesan (US-1603 AC6)", () => {
  const selesai = (o: Partial<Detail> = {}): Detail =>
    detail({ status: "completed", urgency: "closed", seconds_remaining: null, request_type: "restriction", processing_status: "restricted", ...o });

  test("Selesai atas pembatasan menjelaskan akibatnya di catatan, pilihan, dan konfirmasi", async () => {
    const putuskan = vi.fn(() => berubah("completed"));
    render(
      <DetailHakSubjek
        csrfToken="csrf"
        requestId={ID}
        klien={klienUji({ detail: () => ok(detail({ status: "in_progress", request_type: "restriction" })), putuskan })}
      />,
    );
    await screen.findByText("Keputusan dan tanggapan");
    expect(screen.getByText(/menerapkan status "Pemrosesan dibatasi" pada akun pasien/)).toBeTruthy();
    expect(screen.getByText("Normal")).toBeTruthy();
    fireEvent.click(screen.getByRole("radio", { name: /Selesai/ }));
    fireEvent.change(screen.getByLabelText("Tanggapan kepada pasien"), { target: { value: "Pemrosesan data Anda kami batasi." } });
    fireEvent.click(screen.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/langsung berstatus "Pemrosesan dibatasi"/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Selesaikan permintaan" }));
    await waitFor(() => {
      expect(putuskan).toHaveBeenCalledWith(ID, { hasil: "completed", tanggapan: "Pemrosesan data Anda kami batasi." });
    });
    expect(await screen.findByText(/Akun pasien kini berstatus "Pemrosesan dibatasi"/)).toBeTruthy();
  });

  test("pembatasan atas anggota keluarga tidak dapat dinyatakan Selesai", async () => {
    render(
      <DetailHakSubjek
        csrfToken="csrf"
        requestId={ID}
        klien={klienUji({ detail: () => ok(detail({ status: "in_progress", request_type: "objection", subject_is_account_owner: false })) })}
      />,
    );
    await screen.findByText("Keputusan dan tanggapan");
    expect(screen.getByRole<HTMLInputElement>("radio", { name: /Selesai/ }).disabled).toBe(true);
    expect(screen.getByText("Belum tersedia untuk anggota keluarga.")).toBeTruthy();
    expect(screen.getByText(/belum pada anggota keluarga/)).toBeTruthy();
  });

  test("pembatasan yang Selesai dan masih berlaku dapat dicabut atas permintaan pasien setelah dikonfirmasi", async () => {
    const cabutPembatasan = vi.fn(() => ok({ request_id: ID, processing_status: "consent_withdrawn" as const, changed_at: "2027-03-02T04:00:00Z" }));
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: () => ok(selesai()), cabutPembatasan })} />);
    const panel = await screen.findByRole("region", { name: "Pembatasan pemrosesan" });
    expect(within(panel).getByText("Pemrosesan dibatasi")).toBeTruthy();
    // Pembatasan hanya punya satu alasan: langsung terpilih.
    expect(within(panel).getByRole<HTMLInputElement>("radio", { name: /Atas permintaan pasien/ }).checked).toBe(true);
    expect(within(panel).queryByRole("radio", { name: /Keberatan sudah diputuskan/ })).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "Cabut pembatasan" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/kembali ke status sebelum dibatasi/)).toBeTruthy();
    expect(within(dialog).getByText("Alasan: Atas permintaan pasien")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cabut pembatasan" }));
    await waitFor(() => {
      expect(cabutPembatasan).toHaveBeenCalledWith(ID, "patient_request");
    });
    expect(await screen.findByText("Pembatasan dicabut. Status akun pasien: Persetujuan ditarik.")).toBeTruthy();
  });

  test("keberatan: alasan wajib dipilih; 409 menjelaskan pembatasan sudah dicabut dan memuat ulang", async () => {
    const detailFn = vi.fn(() => ok(selesai({ request_type: "objection" })));
    const cabutPembatasan = vi.fn(() => gagal(409, amplopGalat(RC.konflikStatus)));
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: detailFn, cabutPembatasan })} />);
    const panel = await screen.findByRole("region", { name: "Pembatasan pemrosesan" });
    fireEvent.click(within(panel).getByRole("button", { name: "Cabut pembatasan" }));
    expect(await within(panel).findByText("Pilih alasan pencabutan.")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.click(within(panel).getByRole("radio", { name: /Keberatan sudah diputuskan/ }));
    expect(within(panel).queryByText("Pilih alasan pencabutan.")).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "Cabut pembatasan" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Cabut pembatasan" }));
    await waitFor(() => {
      expect(cabutPembatasan).toHaveBeenCalledWith(ID, "objection_decided");
    });
    expect(await screen.findByText(/tidak sedang dibatasi/)).toBeTruthy();
    expect(detailFn).toHaveBeenCalledTimes(2);
  });

  test("pembatasan yang sudah dicabut tidak menawarkan pencabutan; jenis lain tanpa panel", async () => {
    render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienUji({ detail: () => ok(selesai({ processing_status: "normal" })) })} />);
    const panel = await screen.findByRole("region", { name: "Pembatasan pemrosesan" });
    expect(within(panel).getByText(/tidak berlaku lagi/)).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Cabut pembatasan" })).toBeNull();
    cleanup();
    render(
      <DetailHakSubjek
        csrfToken="csrf"
        requestId={ID}
        klien={klienUji({ detail: () => ok(selesai({ request_type: "information", processing_status: "restricted" })) })}
      />,
    );
    await screen.findByText(KETERANGAN);
    expect(screen.queryByRole("region", { name: "Pembatasan pemrosesan" })).toBeNull();
  });
});

describe("klien dan model", () => {
  test("klien memanggil BFF dengan CSRF dan saringan; jaringan putus = 503; galat isian dipetakan", async () => {
    const dipanggil: Request[] = [];
    const fetchUji = (r: Request) => {
      dipanggil.push(r);
      return Promise.resolve(
        new Response(JSON.stringify({ metadata: { rc: "0000" }, data: { items: [], next_cursor: null, has_more: false } }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );
    };
    const k = buatKlienHakSubjek("token-csrf", { basis: "http://bff.test/bff", fetch: fetchUji as unknown as typeof fetch });
    const h = await k.antrean({ status: "open", urgency: "urgent", requestType: "erasure", requestNumber: " ds-270301-b7r1kc" });
    expect(h.ok).toBe(true);
    expect(dipanggil[0]?.url).toBe(
      "http://bff.test/bff/backoffice/v1/data-subject-requests?limit=20&status=open&urgency=urgent&request_type=erasure&request_number=DS-270301-B7R1KC",
    );
    expect(dipanggil[0]?.headers.get("x-csrf-token")).toBe("token-csrf");
    const putus = buatKlienHakSubjek("t", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("putus"))) as unknown as typeof fetch });
    const g = await putus.detail(ID);
    expect(g.ok).toBe(false);
    if (!g.ok) expect(g.status).toBe(503);
    const isian = galat(422, { metadata: { rc: "1001", errors: [{ field: "outcome", code: "erasure_blocked", message: "x" }] } });
    expect(isian.isian["outcome"]).toMatch(/belum dapat dinyatakan Selesai/);
    const keluarga = galat(422, { metadata: { rc: "1001", errors: [{ field: "outcome", code: "restriction_subject_not_account_owner", message: "x" }] } });
    expect(keluarga.isian["outcome"]).toMatch(/belum pada anggota keluarga/);
    const k2 = buatKlienHakSubjek("token-csrf", { basis: "http://bff.test/bff", fetch: fetchUji as unknown as typeof fetch });
    await k2.cabutPembatasan(ID, "objection_decided");
    const cabut = dipanggil.at(-1);
    expect(cabut?.method).toBe("POST");
    expect(cabut?.url).toBe(`http://bff.test/bff/backoffice/v1/data-subject-requests/${ID}/restriction-lift`);
    expect(await cabut?.text()).toBe(JSON.stringify({ reason: "objection_decided" }));
  });

  test("sisa waktu, nomor, jenis yang dapat diselesaikan, dan waktu WIB", () => {
    expect(formatSisa(72 * 3600)).toBe("Sisa 3 hari");
    expect(formatSisa(26 * 3600 + 120)).toBe("Sisa 1 hari 2 jam");
    expect(formatSisa(12 * 3600)).toBe("Sisa 12 jam");
    expect(formatSisa(59 * 60)).toBe("Sisa 59 menit");
    expect(formatSisa(0)).toBe("Lewat 1 menit");
    expect(formatSisa(-3600)).toBe("Lewat 1 jam");
    expect(formatSisa(null)).toBe("-");
    expect(nomorSah("ds-270301-b7r1kc")).toBe(true);
    expect(nomorSah("DS-270301-B7R1KO")).toBe(false);
    expect(bolehSelesai("erasure")).toBe(false);
    expect(bolehSelesai("information")).toBe(true);
    expect(bolehSelesai("restriction", true)).toBe(true);
    expect(bolehSelesai("restriction", false)).toBe(false);
    expect(bolehSelesai("objection", null)).toBe(false);
    expect(membatasi("objection")).toBe(true);
    expect(membatasi("rectification")).toBe(false);
    expect(alasanCabutUntuk("restriction")).toEqual(["patient_request"]);
    expect(alasanCabutUntuk("objection")).toEqual(["objection_decided", "patient_request"]);
    expect(alasanCabutUntuk("erasure")).toEqual([]);
    expect(formatWib("2027-03-04T03:00:00Z")).toBe("4 Mar 2027, 10.00 WIB");
  });

  test("halaman terpasang", () => {
    expect(typeof halamanAntrean.default).toBe("function");
    expect(typeof halamanDetail.default).toBe("function");
  });
});
