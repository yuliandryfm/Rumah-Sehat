import { RC, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, pesanPerIsian, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import type { SebabUbahJadwal, StatusPesanan } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type PesananKorporat = S["BackofficeCorporateOrderSummaryDto"];
export type DetailPesananKorporat = S["BackofficeCorporateOrderDetailDto"];
export type HasilJadwal = S["CorporateOrderScheduledDto"];
export type DaftarKehadiran = S["BackofficeAttendanceListDto"];
export type PesertaKehadiran = S["BackofficeAttendanceItemDto"];
export type HasilCatatKehadiran = S["AttendanceRecordedDto"];
/** Status yang dapat dicatat dari laporan klinik (KEPUTUSAN-1788). */
export type StatusCatatKehadiran = "attended" | "absent";
export type HasilCatatRingkasan = S["ResultSummaryRecordedDto"];
/** Kesimpulan kelaikan yang dapat dicatat dari laporan klinik (KEPUTUSAN-1789; daftar final menunggu PT-65). */
export type KesimpulanHasil = "fit" | "fit_with_notes" | "temporarily_unfit";
/** Kode galat per catatan ringkasan untuk peserta yang tidak tercatat Hadir (KEPUTUSAN-2813). */
export const KODE_ISIAN_TIDAK_HADIR = "not_attended";
/** Kode galat `records[i].identity_confirmed` untuk konfirmasi identitas peserta yang tidak Hadir (US-1915 AC4). */
export const KODE_ISIAN_IDENTITAS_TANPA_HADIR = "requires_attended";
/** Satu catatan kehadiran yang dikirim; `identity_confirmed` selalu eksplisit (bawaan tidak dicentang, PT-66). */
export interface CatatanKehadiran {
  readonly participant_ref: string;
  readonly status: StatusCatatKehadiran;
  /** Laporan klinik menyatakan identitas peserta sudah dicocokkan di lokasi; hanya `true` untuk Hadir. */
  readonly identity_confirmed: boolean;
}

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Pesan per isian dari `metadata.errors` (mis. `starts_at`). */
  readonly isian: Readonly<Record<string, string>>;
  /** Kode per isian dari `metadata.errors` (mis. `records[1].participant_ref` = `not_attended`); hanya untuk `422`. */
  readonly kodeIsian?: Readonly<Record<string, string>>;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

export interface Halaman {
  readonly items: readonly PesananKorporat[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

/** Teks per kode, dipilih dari kode (bukan dari isi respons mentah). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.pesananBelumLunas]: "Pesanan belum lunas, jadi belum dapat dijadwalkan.",
  [RC.kehadiranBelumTersedia]: "Kehadiran hanya dapat dicatat untuk pesanan Terjadwal atau Selesai.",
  [RC.kehadiranSebelumHariLayanan]: "Kehadiran baru dapat dicatat mulai hari pelaksanaan.",
  [RC.konflikStatus]: "Pesanan ini sudah tidak dapat dijadwalkan (status berubah, misalnya sudah terjadwal atau dibatalkan). Muat ulang halaman.",
  [RC.penutupanMenunggu]: "Pesanan ini sedang diajukan untuk ditutup manual oleh Keuangan, jadi jadwalnya tidak dapat diubah.",
};

/** Teks khusus perubahan jadwal: 3005 di sini berarti status berubah atau jadwal sudah diubah orang lain. */
const PESAN_KODE_UBAH: Record<string, string> = {
  [RC.konflikStatus]: "Jadwal tidak dapat diubah: pesanan sudah tidak Terjadwal atau jadwalnya baru saja diubah orang lain. Muat ulang halaman.",
  [RC.pesananBelumLunas]: "Invoice pesanan ini tidak berstatus Lunas, jadi jadwalnya tidak dapat diubah.",
};

/** Teks khusus pencatatan ringkasan hasil (US-1914): 3005 di sini berarti ringkasan sedang dicatat bersamaan. */
const PESAN_KODE_RINGKASAN: Record<string, string> = {
  [RC.ringkasanHasilBelumTersedia]: "Ringkasan hasil hanya dapat dicatat untuk pesanan Terjadwal atau Selesai.",
  [RC.ringkasanHasilSebelumHariLayanan]: "Ringkasan hasil baru dapat dicatat mulai hari pelaksanaan.",
  [RC.konflikStatus]: "Ringkasan sedang dicatat bersamaan oleh pengguna lain. Tunggu sebentar, lalu simpan lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Layanan Pelanggan.",
  404: "Pesanan tidak ditemukan.",
  422: "Isian tidak valid. Periksa tanggal dan jam lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatPesanan(status: number, badan: unknown, ubahJadwal = false, ringkasan = false): Gagal {
  const kode = bacaGalat(badan).kode;
  const tabelKhusus = ringkasan ? PESAN_KODE_RINGKASAN : ubahJadwal ? PESAN_KODE_UBAH : null;
  const khusus = tabelKhusus !== null && kode !== null ? tabelKhusus[kode] : undefined;
  const pesan = khusus ?? (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  if (status !== 422) return { ok: false, status, kode, pesan, isian: {} };
  const galat = bacaGalat(badan);
  const kodeIsian: Record<string, string> = {};
  for (const e of galat.errors) if (!(e.field in kodeIsian)) kodeIsian[e.field] = e.code;
  return { ok: false, status, kode, pesan, isian: pesanPerIsian(galat), kodeIsian };
}

export interface KlienPesananKorporat {
  /** Pesanan semua perusahaan, terbaru dulu; `status` menyaring status terkini, `nomor` nomor pesanan penuh atau sebagian (TD-850). */
  daftar(status?: StatusPesanan, cursor?: string, nomor?: string): Promise<Hasil<Halaman>>;
  detail(id: string): Promise<Hasil<DetailPesananKorporat>>;
  /** Menetapkan jadwal (US-1911 AC1); `mulai` RFC 3339 dengan offset zona klinik. */
  jadwalkan(id: string, mulai: string): Promise<Hasil<HasilJadwal>>;
  /** Peserta pesanan dengan kehadiran berlaku (US-1912, KEPUTUSAN-1788); server mencatat pembukaan (E-05). */
  kehadiran(id: string, cursor?: string): Promise<Hasil<DaftarKehadiran>>;
  /** Mencatat kehadiran dari laporan klinik tanpa integrasi; satu catatan salah menolak semuanya. */
  catatKehadiran(id: string, catatan: readonly CatatanKehadiran[]): Promise<Hasil<HasilCatatKehadiran>>;
  /**
   * Mencatat ringkasan hasil (kesimpulan kelaikan) dari laporan klinik tanpa integrasi (US-1914, KEPUTUSAN-2600). Hanya
   * menulis: respons tanpa kesimpulan (AC4). Satu catatan salah menolak seluruh permintaan.
   */
  catatRingkasan(
    id: string,
    catatan: readonly { readonly participant_ref: string; readonly conclusion: KesimpulanHasil }[],
  ): Promise<Hasil<HasilCatatRingkasan>>;
  /**
   * Mengubah jadwal pesanan Terjadwal (KEPUTUSAN-1791); `revisi` = revisi jadwal yang sedang tampil (perlindungan
   * perubahan bersamaan). `sebab` kode tetap, tanpa teks bebas.
   */
  ubahJadwal(id: string, mulai: string, sebab: SebabUbahJadwal, revisi: number): Promise<Hasil<HasilJadwal>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPesananKorporat(csrfToken: string, opsi: OpsiKlien = {}): KlienPesananKorporat {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T, ubahJadwal = false, ringkasan = false): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatPesanan(503, null);
    }
    if (!r.response.ok) return galatPesanan(r.response.status, r.error, ubahJadwal, ringkasan);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (status, cursor, nomor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-orders", {
          params: {
            query: {
              limit: 20,
              ...(status === undefined ? {} : { status }),
              ...(nomor === undefined || nomor.trim() === "" ? {} : { q: nomor.trim() }),
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (r) => bacaHalaman<PesananKorporat>(r.data),
      ),
    detail: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-orders/{corporate_order_id}", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as DetailPesananKorporat,
      ),
    kehadiran: (id, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-orders/{corporate_order_id}/attendance", {
          params: { path: { corporate_order_id: id }, query: { limit: 100, ...(cursor === undefined ? {} : { cursor }) } },
        }),
        (r) => bacaData(r.data) as DaftarKehadiran,
      ),
    catatKehadiran: (id, catatan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-orders/{corporate_order_id}/attendance", {
          params: { path: { corporate_order_id: id } },
          body: {
            records: catatan.map((x) => ({ participant_ref: x.participant_ref, status: x.status, identity_confirmed: x.identity_confirmed })),
          },
        }),
        (r) => bacaData(r.data) as HasilCatatKehadiran,
      ),
    catatRingkasan: (id, catatan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-orders/{corporate_order_id}/result-summaries", {
          params: { path: { corporate_order_id: id } },
          body: { records: catatan.map((x) => ({ participant_ref: x.participant_ref, conclusion: x.conclusion })) },
        }),
        (r) => bacaData(r.data) as HasilCatatRingkasan,
        false,
        true,
      ),
    jadwalkan: (id, mulai) =>
      kerjakan(
        c.PUT("/backoffice/v1/corporate-orders/{corporate_order_id}/schedule", {
          params: { path: { corporate_order_id: id } },
          body: { starts_at: mulai },
        }),
        (r) => bacaData(r.data) as HasilJadwal,
      ),
    ubahJadwal: (id, mulai, sebab, revisi) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes", {
          params: { path: { corporate_order_id: id } },
          body: { starts_at: mulai, reason_code: sebab, expected_revision: revisi },
        }),
        (r) => bacaData(r.data) as HasilJadwal,
        true,
      ),
  };
}
