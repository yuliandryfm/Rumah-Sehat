// TD-2700: centang "Identitas dicocokkan" saat Layanan Pelanggan mencatat kehadiran (US-1915 AC4, PT-66 centang
// eksplisit, KEPUTUSAN-3822). Berkas terpisah dari pesanan-korporat.test.tsx dan kehadiran-ponsel.test.tsx supaya tidak
// bertabrakan dengan perubahan lain; tata letak ponsel dibuktikan E2E (korporat-pelaksanaan.spec.ts PL-4b).
import { RC } from "@rs/api-client";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import type { DaftarKehadiran, Gagal, Hasil, HasilCatatKehadiran, KlienPesananKorporat, PesertaKehadiran } from "../../lib/pesanan-korporat/klien.ts";
import { KehadiranPesananKorporat } from "./KehadiranPesananKorporat.tsx";

beforeAll(() => {
  document.documentElement.lang = "id";
});
afterEach(cleanup);

async function pelanggaranA11y(wadah: HTMLElement): Promise<string[]> {
  const hasil = await axe.run(wadah, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"] },
    rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
  });
  return hasil.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const ID = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
const REF_ANDI = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a31";
const REF_BUNGA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a32";
const REF_CITRA = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a33";

const peserta = (o: Partial<PesertaKehadiran> & Pick<PesertaKehadiran, "participant_ref" | "full_name">): PesertaKehadiran => ({
  birth_date: "1990-04-12",
  employee_number: null,
  attendance_status: "not_recorded",
  recorded_by: null,
  identity_confirmed: false,
  recorded_at: null,
  ...o,
});

/** Andi Hadir dan identitas dicocokkan; Bunga belum dicatat; Citra Hadir tanpa konfirmasi identitas. */
const daftar = (items?: readonly PesertaKehadiran[]): DaftarKehadiran => ({
  counts: { total: 3, attended: 2, absent: 0, not_recorded: 1 },
  recordable: true,
  items: [
    ...(items ?? [
      peserta({
        participant_ref: REF_ANDI,
        full_name: "Andi Pratama",
        attendance_status: "attended",
        recorded_by: "backoffice",
        identity_confirmed: true,
        recorded_at: "2027-01-20T02:15:00Z",
      }),
      peserta({ participant_ref: REF_BUNGA, full_name: "Bunga Lestari" }),
      peserta({
        participant_ref: REF_CITRA,
        full_name: "Citra Ayu",
        attendance_status: "attended",
        recorded_by: "backoffice",
        recorded_at: "2027-01-20T02:20:00Z",
      }),
    ]),
  ],
  next_cursor: null,
  has_more: false,
});

const ok = <T,>(data: T): Promise<Hasil<T>> => Promise.resolve({ ok: true as const, data });
const tidakDipakai = () => Promise.reject(new Error("tidak dipanggil"));

function klien(o: Partial<KlienPesananKorporat> = {}): KlienPesananKorporat {
  return {
    daftar: tidakDipakai,
    detail: tidakDipakai,
    jadwalkan: tidakDipakai,
    kehadiran: () => ok(daftar()),
    catatKehadiran: () => ok({ recorded_count: 1, unchanged_count: 0 }),
    catatRingkasan: tidakDipakai,
    ubahJadwal: tidakDipakai,
    ...o,
  };
}

function pilihKehadiran(nama: string, opsi: string): void {
  fireEvent.click(screen.getByRole("combobox", { name: `Kehadiran ${nama}` }));
  fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: opsi }));
}

const centang = (nama: string) => screen.queryByRole<HTMLInputElement>("checkbox", { name: `Identitas dicocokkan: ${nama}` });
/** Kotak centang yang wajib ada (gagal bila tidak tampil). */
function kotakCentang(nama: string): HTMLInputElement {
  const c = centang(nama);
  if (c === null) throw new Error(`centang ${nama} tidak tampil`);
  return c;
}
const tombolSimpan = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Simpan kehadiran/ });

// trace: TD-2700, US-1915 AC4, PT-66, KEPUTUSAN-3822
describe("centang Identitas dicocokkan saat mencatat kehadiran (TD-2700)", () => {
  test("Hadir baru dimulai tanpa centang; centang dikirim eksplisit; catatan berlaku menampilkan keadaan identitas", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 1, unchanged_count: 0 }));
    const { container } = render(<KehadiranPesananKorporat klien={klien({ catatKehadiran })} pesananId={ID} />);
    const tabel = await screen.findByRole("table", { name: "Kehadiran peserta" });
    // Kolom Tercatat: keadaan identitas hanya untuk peserta Hadir.
    const baris = (nama: string) => within(tabel).getByRole("row", { name: new RegExp(nama) });
    expect(within(baris("Andi Pratama")).getByText("Identitas dicocokkan", { selector: ".bo-sub" })).toBeTruthy();
    expect(within(baris("Citra Ayu")).getByText("Identitas belum dicocokkan")).toBeTruthy();
    expect(within(baris("Bunga Lestari")).queryByText(/Identitas/, { selector: ".bo-sub" })).toBeNull();
    // Centang mengikuti catatan berlaku; peserta belum dicatat tidak punya centang.
    expect(centang("Andi Pratama")?.checked).toBe(true);
    expect(centang("Citra Ayu")?.checked).toBe(false);
    expect(centang("Bunga Lestari")).toBeNull();
    expect(screen.getByText(/Centang Identitas dicocokkan hanya bila laporan klinik menyatakan/)).toBeTruthy();

    pilihKehadiran("Bunga Lestari", "Hadir");
    // Negatif: Hadir baru tidak pernah tercentang otomatis (PT-66).
    expect(centang("Bunga Lestari")?.checked).toBe(false);
    fireEvent.click(kotakCentang("Bunga Lestari"));
    expect(centang("Bunga Lestari")?.checked).toBe(true);
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [{ participant_ref: REF_BUNGA, status: "attended", identity_confirmed: true }]);
    });
    const info = await screen.findByText(/Kehadiran 1 peserta tersimpan/);
    expect(info.textContent).not.toMatch(/belum ditandai/);
  });

  test("negatif: Hadir disimpan tanpa centang dikirim identity_confirmed false dan diberi tahu hasil lab lengkap belum dikirim", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 1, unchanged_count: 0 }));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran })} pesananId={ID} />);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    pilihKehadiran("Bunga Lestari", "Hadir");
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [{ participant_ref: REF_BUNGA, status: "attended", identity_confirmed: false }]);
    });
    expect(
      await screen.findByText(/1 peserta Hadir belum ditandai identitasnya dicocokkan, jadi hasil lab lengkapnya belum dikirim ke akun peserta\./),
    ).toBeTruthy();
  });

  test("negatif: mencentang lalu melepas centang bukan perubahan; mencentang catatan Hadir lama adalah koreksi", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 2, unchanged_count: 0 }));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran })} pesananId={ID} />);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    fireEvent.click(kotakCentang("Citra Ayu"));
    expect(tombolSimpan().textContent).toBe("Simpan kehadiran (1)");
    fireEvent.click(kotakCentang("Citra Ayu"));
    expect(tombolSimpan().disabled).toBe(true);
    // Koreksi dua arah: Citra dikonfirmasi, konfirmasi Andi dicabut (status tetap Hadir).
    fireEvent.click(kotakCentang("Citra Ayu"));
    fireEvent.click(kotakCentang("Andi Pratama"));
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (2)" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [
        { participant_ref: REF_CITRA, status: "attended", identity_confirmed: true },
        { participant_ref: REF_ANDI, status: "attended", identity_confirmed: false },
      ]);
    });
  });

  test("negatif: Tidak hadir tanpa centang dan selalu dikirim false; kembali ke Hadir dimulai tanpa centang", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 1, unchanged_count: 0 }));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran })} pesananId={ID} />);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    // Andi tercatat Hadir dan dikonfirmasi: diubah ke Tidak hadir, centang hilang.
    pilihKehadiran("Andi Pratama", "Tidak hadir");
    expect(centang("Andi Pratama")).toBeNull();
    // Kembali Hadir dari draf Tidak hadir: centang tidak terbawa (draf Hadir tanpa centang = koreksi catatan berlaku).
    pilihKehadiran("Andi Pratama", "Hadir");
    expect(centang("Andi Pratama")?.checked).toBe(false);
    pilihKehadiran("Andi Pratama", "Tidak hadir");
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [{ participant_ref: REF_ANDI, status: "absent", identity_confirmed: false }]);
    });
  });

  test("negatif: penolakan server 422 requires_attended menyebut nama peserta; 422 lain tidak memakai teks tanggal dan jam", async () => {
    const tolakIdentitas: Gagal = {
      ok: false,
      status: 422,
      kode: RC.dataTidakValid,
      pesan: "Isian tidak valid. Periksa tanggal dan jam lalu coba lagi.",
      isian: { "records[0].identity_confirmed": "Konfirmasi identitas hanya untuk peserta yang hadir" },
      kodeIsian: { "records[0].identity_confirmed": "requires_attended" },
    };
    let jawab: Gagal = tolakIdentitas;
    const catatKehadiran = vi.fn(() => Promise.resolve(jawab));
    const kehadiran = vi.fn(() => ok(daftar()));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran, kehadiran })} pesananId={ID} />);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    fireEvent.click(kotakCentang("Citra Ayu"));
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    expect(
      await screen.findByText(/Identitas dicocokkan hanya dapat dicentang untuk peserta Hadir: Citra Ayu\. .*Periksa pilihan lalu simpan lagi\./),
    ).toBeTruthy();
    // Daftar dimuat ulang supaya status terbaru tampil; draf tetap untuk diperiksa.
    expect(kehadiran).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(/tanggal dan jam/)).toBeNull();

    jawab = { ok: false, status: 422, kode: RC.dataTidakValid, pesan: "Isian tidak valid. Periksa tanggal dan jam lalu coba lagi.", isian: {}, kodeIsian: {} };
    fireEvent.click(screen.getByRole("button", { name: "Simpan kehadiran (1)" }));
    expect(await screen.findByText("Isian kehadiran tidak diterima. Muat ulang halaman, periksa pilihan, lalu simpan lagi.")).toBeTruthy();
    expect(screen.queryByText(/hanya dapat dicentang/)).toBeNull();
    expect(screen.queryByText(/tanggal dan jam/)).toBeNull();
  });

  // trace: KEPUTUSAN-4032 (jadwal diundur: peserta yang sudah tercatat Hadir langsung diproses)
  test("sebelum hari pelaksanaan jadwal yang diundur: hanya peserta yang sudah Hadir dapat dikoreksi", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 1, unchanged_count: 0 }));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran, kehadiran: () => ok({ ...daftar(), recordable: false }) })} pesananId={ID} />);
    await screen.findByText("Belum hari pelaksanaan");
    expect(screen.getByText(/Peserta yang sudah tercatat Hadir tetap dapat dikoreksi/)).toBeTruthy();
    // Negatif: peserta yang belum dicatat menunggu hari pelaksanaan.
    expect(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }).hasAttribute("disabled")).toBe(true);
    expect(centang("Andi Pratama")?.disabled).toBe(false);
    expect(centang("Citra Ayu")?.disabled).toBe(false);
    fireEvent.click(kotakCentang("Citra Ayu"));
    fireEvent.click(tombolSimpan());
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledTimes(1);
    });
  });

  // trace: TD-2896, KEPUTUSAN-4032
  test("sebelum hari pelaksanaan: Hadir menjadi Tidak hadir dikonfirmasi dulu; batal tidak mengirim apa pun", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 2, unchanged_count: 0 }));
    const { container } = render(
      <KehadiranPesananKorporat klien={klien({ catatKehadiran, kehadiran: () => ok({ ...daftar(), recordable: false }) })} pesananId={ID} />,
    );
    await screen.findByText("Belum hari pelaksanaan");
    pilihKehadiran("Andi Pratama", "Tidak hadir");
    fireEvent.click(kotakCentang("Citra Ayu"));
    fireEvent.click(tombolSimpan());
    const panel = screen.getByRole("group", { name: "Simpan sebagai Tidak hadir?" });
    expect(panel.textContent).toMatch(/1 peserta diubah dari Hadir menjadi Tidak hadir.*tidak dapat dibatalkan sampai hari itu/);
    expect(within(panel).getByRole("list").textContent).toBe("Andi Pratama");
    expect(within(panel).getByText("1 perubahan lain ikut disimpan.")).toBeTruthy();
    expect(catatKehadiran).not.toHaveBeenCalled();
    expect(await pelanggaranA11y(container)).toEqual([]);
    fireEvent.click(within(panel).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("group", { name: "Simpan sebagai Tidak hadir?" })).toBeNull();
    expect(catatKehadiran).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(tombolSimpan());
    // Draf berubah saat panel terbuka: panel ditutup supaya yang dikonfirmasi selalu yang akan dikirim.
    fireEvent.click(tombolSimpan());
    fireEvent.click(kotakCentang("Citra Ayu"));
    expect(screen.queryByRole("group", { name: "Simpan sebagai Tidak hadir?" })).toBeNull();
    fireEvent.click(tombolSimpan());
    fireEvent.click(within(screen.getByRole("group", { name: "Simpan sebagai Tidak hadir?" })).getByRole("button", { name: "Simpan kehadiran" }));
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledWith(ID, [{ participant_ref: REF_ANDI, status: "absent", identity_confirmed: false }]);
    });
  });

  test("negatif: mulai hari pelaksanaan Hadir menjadi Tidak hadir disimpan langsung tanpa konfirmasi", async () => {
    const catatKehadiran = vi.fn(() => ok<HasilCatatKehadiran>({ recorded_count: 1, unchanged_count: 0 }));
    render(<KehadiranPesananKorporat klien={klien({ catatKehadiran })} pesananId={ID} />);
    await screen.findByRole("table", { name: "Kehadiran peserta" });
    pilihKehadiran("Andi Pratama", "Tidak hadir");
    fireEvent.click(tombolSimpan());
    expect(screen.queryByRole("group", { name: "Simpan sebagai Tidak hadir?" })).toBeNull();
    await waitFor(() => {
      expect(catatKehadiran).toHaveBeenCalledTimes(1);
    });
  });

  // trace: TD-2897 (peserta Hadir di halaman yang belum dimuat)
  test("peserta Hadir hanya di halaman berikutnya: tidak menyatakan belum dapat dicatat, tombol simpan tetap ada", async () => {
    const halamanSatu = daftar([peserta({ participant_ref: REF_BUNGA, full_name: "Bunga Lestari" })]);
    render(
      <KehadiranPesananKorporat
        klien={klien({ kehadiran: () => ok({ ...halamanSatu, recordable: false, has_more: true, next_cursor: "k1" }) })}
        pesananId={ID}
      />,
    );
    await screen.findByText("Belum hari pelaksanaan");
    expect(screen.getByText(/tetap dapat dikoreksi\. Pilih Tampilkan lebih banyak untuk menemukannya\./)).toBeTruthy();
    expect(screen.queryByText("Kehadiran dapat dicatat mulai hari pelaksanaan pesanan.")).toBeNull();
    expect(tombolSimpan().disabled).toBe(true);
  });

  test("negatif: sebelum hari pelaksanaan tanpa peserta Hadir semua isian nonaktif dan tombol simpan tidak tampil", async () => {
    const belum = daftar([peserta({ participant_ref: REF_BUNGA, full_name: "Bunga Lestari" })]);
    render(<KehadiranPesananKorporat klien={klien({ kehadiran: () => ok({ ...belum, counts: { total: 1, attended: 0, absent: 0, not_recorded: 1 }, recordable: false }) })} pesananId={ID} />);
    await screen.findByText("Kehadiran dapat dicatat mulai hari pelaksanaan pesanan.");
    expect(screen.getByRole("combobox", { name: "Kehadiran Bunga Lestari" }).hasAttribute("disabled")).toBe(true);
    expect(screen.queryByRole("button", { name: /^Simpan kehadiran/ })).toBeNull();
  });
});
