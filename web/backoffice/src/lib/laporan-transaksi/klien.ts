import {
  RC,
  bacaDaftar,
  bacaData,
  bacaGalat,
  bacaHalaman,
  createBackofficeClient,
  type BackofficeComponents,
} from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import { BATAS_BARIS_EKSPOR, paramSaringan, type Saringan } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type Transaksi = S["TransactionDto"];
export type RingkasanTransaksi = S["TransactionSummaryDto"];
export type HasilEkspor = S["TransactionExportDto"];

/** Rekanan untuk pilihan saringan (daftar keuangan rekanan). */
export interface PilihanRekanan {
  readonly id: string;
  readonly nama: string;
}

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Hasil melebihi batas ringkasan dan ekspor (422 pada `$query`). */
  readonly terlaluBanyak: boolean;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Satu halaman laporan. `berikutnya` = cursor halaman berikutnya, `null` bila sudah habis. */
export interface HalamanTransaksi {
  readonly item: readonly Transaksi[];
  readonly berikutnya: string | null;
}

/** Teks per kode, dipilih dari kode (bukan dari isi respons mentah). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Laporan ini hanya untuk sub-peran Keuangan dan Super Admin; ekspor hanya untuk Keuangan.",
  422: "Saringan tidak valid. Periksa tanggal dan pilihan Anda.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  500: "Data transaksi tidak dapat disusun. Laporkan ke tim teknis dengan kode referensi halaman.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Ekspor ditolak batas laju atau karena ekspor lain sedang berjalan (`429`, TD-1622). */
export const PESAN_EKSPOR_DIBATASI =
  "Ekspor terlalu sering, atau ekspor lain sedang disiapkan. Tunggu sekitar satu menit, lalu coba lagi. Belum ada berkas yang dibuat.";

const PESAN_TERLALU_BANYAK = `Hasil lebih dari ${BATAS_BARIS_EKSPOR.toLocaleString("id-ID")} transaksi. Persempit periode atau saringan.`;

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatLaporan(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const terlaluBanyak = status === 422 && g.errors.some((e) => e.field === "$query" && e.code === "out_of_range");
  const pesan =
    (terlaluBanyak ? PESAN_TERLALU_BANYAK : undefined) ??
    (g.kode === null ? undefined : PESAN_KODE[g.kode]) ??
    PESAN_STATUS[status] ??
    "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, terlaluBanyak };
}

/** Ukuran halaman di layar. */
export const UKURAN_HALAMAN = 20;

export interface KlienLaporan {
  daftar(s: Saringan, cursor: string | null): Promise<Hasil<HalamanTransaksi>>;
  ringkasan(s: Saringan): Promise<Hasil<RingkasanTransaksi>>;
  ekspor(s: Saringan): Promise<Hasil<HasilEkspor>>;
  /** Rekanan untuk saringan; sub-peran tanpa akses ke daftar rekanan mendapat galat (saringan rekanan disembunyikan). */
  rekanan(): Promise<Hasil<readonly PilihanRekanan[]>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienLaporan(csrfToken: string, opsi: OpsiKlien = {}): KlienLaporan {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(panggil: () => Promise<Respons>, baca: (data: unknown) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await panggil();
    } catch {
      return galatLaporan(503, null);
    }
    if (!r.response.ok) return galatLaporan(r.response.status, r.error);
    return { ok: true, data: baca(r.data) };
  };
  return {
    daftar: (s, cursor) =>
      kerjakan(
        () =>
          c.GET("/backoffice/v1/patient-transactions", {
            params: { query: { ...paramSaringan(s), limit: UKURAN_HALAMAN, ...(cursor === null ? {} : { cursor }) } },
          }),
        (d) => {
          const h = bacaHalaman<Transaksi>(d);
          return { item: h.items, berikutnya: h.hasMore ? h.nextCursor : null };
        },
      ),
    ringkasan: (s) =>
      kerjakan(
        () => c.GET("/backoffice/v1/patient-transactions/summary", { params: { query: paramSaringan(s) } }),
        (d) => bacaData(d) as RingkasanTransaksi,
      ),
    ekspor: async (s) => {
      const h = await kerjakan(
        () => c.GET("/backoffice/v1/patient-transactions/export", { params: { query: paramSaringan(s) } }),
        (d) => bacaData(d) as HasilEkspor,
      );
      if (h.ok) return h;
      if (h.status === 403) return { ...h, pesan: "Ekspor hanya untuk sub-peran Keuangan." };
      // Batas ekspor per akun per menit dan ekspor bersamaan (TD-1622): tidak ada berkas dan tidak tercatat.
      if (h.kode === RC.terlaluBanyakPermintaan) return { ...h, pesan: PESAN_EKSPOR_DIBATASI };
      return h;
    },
    rekanan: () =>
      kerjakan(
        () => c.GET("/backoffice/v1/partner-finance"),
        (d) =>
          (bacaDaftar(d) ?? [])
            .map((p) => p as S["PartnerFinanceSummaryDto"])
            .map((p) => ({ id: p.partner_id, nama: p.display_name }))
            .sort((a, b) => a.nama.localeCompare(b.nama, "id-ID")),
      ),
  };
}
