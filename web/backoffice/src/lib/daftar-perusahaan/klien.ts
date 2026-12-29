import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import {
  UKURAN_HALAMAN_PANEL,
  type DaftarHr,
  type HasilUbahStatus,
  type InvoicePerusahaan,
  type PesananPerusahaan,
  type RiwayatStatus,
  type RingkasanPerusahaan,
  type Saringan,
} from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

export type { Gagal, Hasil };

export const KODE_CSRF_DITOLAK = RC.csrfDitolak;

const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Status perusahaan sudah berubah sejak daftar dimuat. Tutup panel lalu muat ulang daftar.",
  [RC.nibDipakaiAktif]:
    "NIB perusahaan ini sudah dipakai perusahaan Aktif lain, sehingga perusahaan ini tidak dapat diaktifkan kembali. Selesaikan dulu perusahaan dengan NIB yang sama.",
};

/** Pesan 422 penonaktifan/pengaktifan kembali: satu-satunya isian adalah alasan. */
const PESAN_ALASAN_TIDAK_SAH = "Alasan tidak dapat disimpan. Tulis 1 sampai 500 karakter tanpa karakter khusus.";

/** Galat ubah status perusahaan: seperti {@link galatDaftarPerusahaan}, kecuali 422 yang menunjuk alasan. */
export function galatUbahStatus(status: number, badan: unknown): Gagal {
  const g = galatDaftarPerusahaan(status, badan);
  return status === 422 ? { ...g, pesan: PESAN_ALASAN_TIDAK_SAH } : g;
}

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda tidak memiliki sub-peran Verifikator.",
  404: "Perusahaan tidak ditemukan atau sudah dihapus. Muat ulang daftar.",
  422: "Saringan tidak valid. Teks pencarian paling banyak 100 karakter.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks dipilih dari kode respons, bukan dari isi respons mentah (isi galat tidak pernah ditampilkan atau dicatat). */
export function galatDaftarPerusahaan(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface HalamanPerusahaan {
  readonly items: readonly RingkasanPerusahaan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

/** Satu muatan pesanan atau invoice di panel, terbaru dulu. */
export interface HalamanPanel<T> {
  readonly items: readonly T[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface KlienDaftarPerusahaan {
  /** Satu halaman daftar perusahaan (terbaru dulu) menurut saringan; tanpa audit (data badan usaha saja). */
  daftar(saringan: Saringan, cursor?: string): Promise<Hasil<HalamanPerusahaan>>;
  /** Anggota HR satu perusahaan (email tersamar); pembukaan dicatat E-05 di server. */
  daftarHr(idPerusahaan: string): Promise<Hasil<DaftarHr>>;
  /** Status saat ini dan riwayat penonaktifan/pengaktifan kembali (US-1916 AC2). */
  riwayatStatus(idPerusahaan: string): Promise<Hasil<RiwayatStatus>>;
  /** Pesanan satu perusahaan, terbaru dulu (US-1916 AC1); tanpa harga per peserta dan data peserta. */
  pesanan(idPerusahaan: string, cursor?: string): Promise<Hasil<HalamanPanel<PesananPerusahaan>>>;
  /** Invoice satu perusahaan, terbaru dulu (US-1916 AC1); tanpa NPWP, alamat, rekening, dan peserta. */
  invoice(idPerusahaan: string, cursor?: string): Promise<Hasil<HalamanPanel<InvoicePerusahaan>>>;
  /** Menonaktifkan perusahaan Aktif dengan alasan tertulis (US-1916 AC2); dicatat E-10 di server. */
  nonaktifkan(idPerusahaan: string, alasan: string): Promise<Hasil<HasilUbahStatus>>;
  /** Mengaktifkan kembali perusahaan Nonaktif dengan alasan tertulis (TD-51); dicatat E-10 di server. */
  aktifkanKembali(idPerusahaan: string, alasan: string): Promise<Hasil<HasilUbahStatus>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienDaftarPerusahaan(csrfToken: string, opsi: OpsiKlien = {}): KlienDaftarPerusahaan {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(
    p: Promise<Respons>,
    ambil: (r: Respons) => T,
    galat: (status: number, badan: unknown) => Gagal = galatDaftarPerusahaan,
  ): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galat(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (s, cursor) => {
      const q = s.q.trim();
      return kerjakan(
        c.GET("/backoffice/v1/corporate-client-summaries", {
          params: {
            query: {
              limit: 20,
              ...(s.status === "" ? {} : { status: s.status }),
              ...(q === "" ? {} : { q }),
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (r) => bacaHalaman<RingkasanPerusahaan>(r.data),
      );
    },
    daftarHr: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members", { params: { path: { corporate_client_id: id } } }),
        (r) => bacaData(r.data) as DaftarHr,
      ),
    riwayatStatus: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/status-changes", { params: { path: { corporate_client_id: id } } }),
        (r) => bacaData(r.data) as RiwayatStatus,
      ),
    pesanan: (id, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/orders", {
          params: {
            path: { corporate_client_id: id },
            query: { limit: UKURAN_HALAMAN_PANEL, ...(cursor === undefined ? {} : { cursor }) },
          },
        }),
        (r) => bacaHalaman<PesananPerusahaan>(r.data),
      ),
    invoice: (id, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/invoices", {
          params: {
            path: { corporate_client_id: id },
            query: { limit: UKURAN_HALAMAN_PANEL, ...(cursor === undefined ? {} : { cursor }) },
          },
        }),
        (r) => bacaHalaman<InvoicePerusahaan>(r.data),
      ),
    nonaktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-clients/{corporate_client_id}/deactivate", {
          params: { path: { corporate_client_id: id } },
          body: { reason: alasan },
        }),
        (r) => bacaData(r.data) as HasilUbahStatus,
        galatUbahStatus,
      ),
    aktifkanKembali: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-clients/{corporate_client_id}/reactivate", {
          params: { path: { corporate_client_id: id } },
          body: { reason: alasan },
        }),
        (r) => bacaData(r.data) as HasilUbahStatus,
        galatUbahStatus,
      ),
  };
}
