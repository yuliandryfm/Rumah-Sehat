import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { galat, type KlienHakSubjek } from "../../lib/hak-subjek/klien.ts";
import type { DetailPermintaan } from "../../lib/hak-subjek/model.ts";
import {
  buatKlienPerbaikan,
  daftarField,
  fieldBerubah,
  galatPerbaikan,
  memicuVerifikasiUlang,
  type DataSubjek,
  type HasilPerbaikan,
  type KlienPerbaikan,
} from "../../lib/hak-subjek/perbaikan.ts";
import { DetailHakSubjek } from "./DetailHakSubjek.tsx";
import { PerbaikanDataSubjek } from "./PerbaikanDataSubjek.tsx";

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const CR = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

const subjek = (o: Partial<DataSubjek> = {}): DataSubjek => ({
  request_id: ID,
  care_recipient_id: CR,
  is_account_owner: true,
  full_name: "Sari Sintetis",
  birth_date: "1990-05-17",
  sex: "female",
  identity_status: "approved",
  ...o,
});

const hasil = (o: Partial<HasilPerbaikan> = {}): HasilPerbaikan => ({
  subject: subjek({ full_name: "Sari Sintetis Benar", identity_status: "pending" }),
  changed_fields: ["full_name"],
  reverification_requested: true,
  corrected_at: "2027-03-01T04:00:00Z",
  ...o,
});

const ok = <T,>(data: T) => Promise.resolve({ ok: true as const, data });

function klienUji(o: Partial<KlienPerbaikan> = {}): KlienPerbaikan {
  return { dataSubjek: () => ok(subjek()), perbaiki: () => ok(hasil()), ...o };
}

const konsol = { log: vi.spyOn(console, "log"), warn: vi.spyOn(console, "warn"), error: vi.spyOn(console, "error") };
beforeEach(() => {
  for (const s of Object.values(konsol)) s.mockImplementation(() => undefined);
});
afterEach(() => {
  cleanup();
  for (const s of Object.values(konsol)) s.mockReset();
});

async function bukaPanel(k: KlienPerbaikan, onKonflik: () => void = () => undefined) {
  render(<PerbaikanDataSubjek csrfToken="csrf" requestId={ID} subjekPemilik={true} onKonflik={onKonflik} klien={k} />);
  fireEvent.click(screen.getByRole("button", { name: "Buka data diri subjek" }));
  return screen.findByLabelText("Nama lengkap");
}

describe("perbaikan data diri subjek (US-1603 AC5)", () => {
  test("data diri baru dibuka atas tindakan petugas, lalu tampil di isian dengan status identitas", async () => {
    const dataSubjek = vi.fn(() => ok(subjek()));
    render(<PerbaikanDataSubjek csrfToken="csrf" requestId={ID} subjekPemilik={true} onKonflik={() => undefined} klien={klienUji({ dataSubjek })} />);
    expect(screen.queryByLabelText("Nama lengkap")).toBeNull();
    expect(screen.getByText(/Pembukaan data diri tercatat di audit trail/)).toBeTruthy();
    expect(dataSubjek).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Buka data diri subjek" }));
    const nama = await screen.findByLabelText<HTMLInputElement>("Nama lengkap");
    expect(dataSubjek).toHaveBeenCalledWith(ID);
    expect(nama.value).toBe("Sari Sintetis");
    expect(screen.getByLabelText<HTMLInputElement>("Tanggal lahir").value).toBe("1990-05-17");
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "Perempuan" }).checked).toBe(true);
    expect(screen.getByText("Disetujui")).toBeTruthy();
    expect(screen.getByText(/mengembalikan status identitas ke Menunggu verifikasi/)).toBeTruthy();
    expect(screen.getByText(/NIK tidak diubah di sini/)).toBeTruthy();
    // Tanpa perubahan, tombol simpan nonaktif.
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Simpan perbaikan" }).disabled).toBe(true);
  });

  test("simpan perbaikan nama: dialog menyebut verifikasi ulang, isian terkirim, hasil diumumkan", async () => {
    const perbaiki = vi.fn(() => ok(hasil()));
    const nama = await bukaPanel(klienUji({ perbaiki }));
    fireEvent.change(nama, { target: { value: "Sari Sintetis Benar" } });
    expect(screen.getByText("Tersimpan: Sari Sintetis")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Simpan perbaikan" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/Yang berubah: nama lengkap\./)).toBeTruthy();
    expect(within(dialog).getByText(/kembali ke Menunggu verifikasi/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Simpan perbaikan" }));
    await screen.findByText(/Perbaikan tersimpan: nama lengkap\. Status identitas kini Menunggu verifikasi/);
    expect(perbaiki).toHaveBeenCalledWith(ID, { namaLengkap: "Sari Sintetis Benar", tanggalLahir: "1990-05-17", jenisKelamin: "female" });
    expect(screen.getByText("Menunggu verifikasi")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Simpan perbaikan" }).disabled).toBe(true);
  });

  test("galat isian dari server ditandai di isiannya; nama kosong ditolak sebelum dikirim", async () => {
    const perbaiki = vi.fn(() =>
      Promise.resolve(
        galatPerbaikanUji(422, [
          { field: "birth_date", code: "age_group_changed", message: "x" },
          { field: "full_name", code: "invalid_format", message: "x" },
        ]),
      ),
    );
    const nama = await bukaPanel(klienUji({ perbaiki }));
    fireEvent.change(nama, { target: { value: "   " } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perbaikan" }));
    expect(screen.getByText("Nama lengkap wajib diisi.")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.change(nama, { target: { value: "Sari 2" } });
    fireEvent.change(screen.getByLabelText("Tanggal lahir"), { target: { value: "2020-01-01" } });
    fireEvent.click(screen.getByRole("button", { name: "Simpan perbaikan" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Simpan perbaikan" }));
    await screen.findAllByText(/menghapus lalu menambahkan ulang anggota keluarga/);
    expect(screen.getByText(/hanya boleh berisi huruf/)).toBeTruthy();
    expect(screen.getByLabelText("Tanggal lahir").getAttribute("aria-invalid")).toBe("true");
  });

  test("409 saat membuka: pesan konflik dan halaman diminta memuat ulang", async () => {
    const onKonflik = vi.fn();
    render(
      <PerbaikanDataSubjek
        csrfToken="csrf"
        requestId={ID}
        subjekPemilik={false}
        onKonflik={onKonflik}
        klien={klienUji({ dataSubjek: () => Promise.resolve(galat(409, { metadata: { rc: "3005" } })) })}
      />,
    );
    expect(screen.getByText(/Buka data diri anggota keluarga pemilik akun/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Buka data diri subjek" }));
    await waitFor(() => {
      expect(onKonflik).toHaveBeenCalled();
    });
    expect(screen.getByText("Data diri gagal dibuka")).toBeTruthy();
  });

  test("panel hanya tampil untuk permintaan perbaikan yang sedang Diproses", async () => {
    const detailDari = (o: Partial<DetailPermintaan>): DetailPermintaan => ({
      request_id: ID,
      request_number: "DS-270301-B7R1KC",
      request_type: "rectification",
      patient_id: "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d",
      care_recipient_id: CR,
      status: "in_progress",
      created_at: "2027-03-01T03:00:00Z",
      due_at: "2027-03-04T03:00:00Z",
      status_changed_at: "2027-03-01T03:30:00Z",
      urgency: "on_track",
      seconds_remaining: 70 * 3600,
      reauthenticated_at: "2027-03-01T02:59:30Z",
      subject_is_account_owner: true,
      detail: "Nama saya salah eja (data sintetis)",
      stages: [],
      response: null,
      processing_status: "normal",
      evidence_attached: false,
      ...o,
    });
    const klienDetail = (d: DetailPermintaan) => ({ detail: () => ok(d) }) as unknown as KlienHakSubjek;
    const { unmount } = render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienDetail(detailDari({}))} klienPerbaikan={klienUji()} />);
    expect(await screen.findByRole("heading", { name: "Perbaikan data diri subjek" })).toBeTruthy();
    unmount();
    for (const o of [{ status: "received" as const }, { request_type: "information" as const }, { status: "completed" as const, urgency: "closed" as const }]) {
      const r = render(<DetailHakSubjek csrfToken="csrf" requestId={ID} klien={klienDetail(detailDari(o))} klienPerbaikan={klienUji()} />);
      await screen.findByText("Nama saya salah eja (data sintetis)");
      expect(screen.queryByRole("heading", { name: "Perbaikan data diri subjek" })).toBeNull();
      r.unmount();
    }
  });
});

function galatPerbaikanUji(status: number, errors: readonly unknown[]) {
  return galatPerbaikan(status, { metadata: { rc: "1001", errors } });
}

describe("klien dan aturan perbaikan", () => {
  test("klien memanggil GET dan PUT subject-profile lewat BFF dengan CSRF; galat isian dipetakan ke teks", async () => {
    const dipanggil: Request[] = [];
    const fetchUji = (r: Request) => {
      dipanggil.push(r);
      const gagalIsian = r.method === "PUT";
      return Promise.resolve(
        new Response(
          JSON.stringify(
            gagalIsian
              ? { metadata: { rc: "1001", errors: [{ field: "birth_date", code: "below_minimum_age", message: "x" }] }, data: {} }
              : { metadata: { rc: "0000" }, data: subjek() },
          ),
          { status: gagalIsian ? 422 : 200, headers: { "content-type": "application/json" } },
        ),
      );
    };
    const k = buatKlienPerbaikan("token-csrf", { basis: "http://bff.test/bff", fetch: fetchUji as unknown as typeof fetch });
    const h = await k.dataSubjek(ID);
    expect(h.ok && h.data.full_name).toBe("Sari Sintetis");
    expect(dipanggil[0]?.url).toBe(`http://bff.test/bff/backoffice/v1/data-subject-requests/${ID}/subject-profile`);
    expect(dipanggil[0]?.headers.get("x-csrf-token")).toBe("token-csrf");
    const g = await k.perbaiki(ID, { namaLengkap: "Sari", tanggalLahir: "2015-01-01", jenisKelamin: "male" });
    expect(dipanggil[1]?.method).toBe("PUT");
    expect(await dipanggil[1]?.text()).toBe(JSON.stringify({ full_name: "Sari", birth_date: "2015-01-01", sex: "male" }));
    expect(g.ok).toBe(false);
    if (!g.ok) {
      expect(g.status).toBe(422);
      expect(g.isian["birth_date"]).toMatch(/usia minimum/);
    }
    const putus = buatKlienPerbaikan("t", { basis: "http://bff.test/bff", fetch: (() => Promise.reject(new Error("putus"))) as unknown as typeof fetch });
    const p = await putus.dataSubjek(ID);
    expect(!p.ok && p.status).toBe(503);
  });

  test("field berubah, pemicu verifikasi ulang, dan kalimat daftar field", () => {
    const awal = subjek();
    expect(fieldBerubah(awal, { namaLengkap: " Sari Sintetis ", tanggalLahir: "1990-05-17", jenisKelamin: "female" })).toEqual([]);
    const semua = fieldBerubah(awal, { namaLengkap: "Sari", tanggalLahir: "1990-05-18", jenisKelamin: "male" });
    expect(semua).toEqual(["full_name", "birth_date", "sex"]);
    expect(memicuVerifikasiUlang(awal, ["sex"])).toBe(false);
    expect(memicuVerifikasiUlang(awal, ["birth_date"])).toBe(true);
    expect(memicuVerifikasiUlang(subjek({ identity_status: "pending" }), ["full_name"])).toBe(false);
    expect(daftarField(["sex"])).toBe("jenis kelamin");
    expect(daftarField(semua)).toBe("nama lengkap, tanggal lahir dan jenis kelamin");
  });
});
