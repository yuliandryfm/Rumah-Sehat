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
  type DetailPermintaan as Detail,
  type ItemPermintaan,
} from "../../lib/hak-subjek/model.ts";
import { AntreanHakSubjek } from "./AntreanHakSubjek.tsx";
import { DetailHakSubjek } from "./DetailHakSubjek.tsx";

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
  test("menampilkan nomor, jenis, status, sisa waktu, batas WIB, dan angka antrean; keterangan pemohon tidak ada di daftar", async () => {
    render(<AntreanHakSubjek csrfToken="csrf" klien={klienUji()} />);
    expect(await screen.findByText("DS-270301-B7R1KC")).toBeTruthy();
    const tabel = screen.getByRole("table");
    expect(within(tabel).getByText("Perbaikan")).toBeTruthy();
    expect(within(tabel).getByText("Diterima")).toBeTruthy();
    expect(within(tabel).getByText("Sisa 3 hari")).toBeTruthy();
    expect(within(tabel).getByText("4 Mar 2027, 10.00 WIB")).toBeTruthy();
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
    expect(within(tabel).getByText("Lewat 1 jam")).toBeTruthy();
    expect(within(tabel).getByText("Lewat batas")).toBeTruthy();
    expect(within(tabel).getByText("Sisa 10 jam")).toBeTruthy();
    expect(within(tabel).getByText("Mendesak")).toBeTruthy();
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
