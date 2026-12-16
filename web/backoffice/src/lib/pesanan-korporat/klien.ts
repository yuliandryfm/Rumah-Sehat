import { RC, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, pesanPerIsian, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import type { StatusPesanan } from "./model.ts";

type S = BackofficeComponents["schemas"];

export type PesananKorporat = S["BackofficeCorporateOrderSummaryDto"];
export type DetailPesananKorporat = S["BackofficeCorporateOrderDetailDto"];
export type HasilJadwal = S["CorporateOrderScheduledDto"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Pesan per isian dari `metadata.errors` (mis. `starts_at`). */
  readonly isian: Readonly<Record<string, string>>;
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
  [RC.konflikStatus]: "Pesanan ini sudah tidak dapat dijadwalkan (status berubah, misalnya sudah terjadwal atau dibatalkan). Muat ulang halaman.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Menu ini hanya untuk sub-peran Layanan Pelanggan.",
  404: "Pesanan tidak ditemukan.",
  422: "Isian tidak valid. Periksa tanggal dan jam lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatPesanan(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan, isian: status === 422 ? pesanPerIsian(bacaGalat(badan)) : {} };
}

export interface KlienPesananKorporat {
  /** Pesanan semua perusahaan, terbaru dulu; `status` menyaring status terkini. */
  daftar(status?: StatusPesanan, cursor?: string): Promise<Hasil<Halaman>>;
  detail(id: string): Promise<Hasil<DetailPesananKorporat>>;
  /** Menetapkan jadwal (US-1911 AC1); `mulai` RFC 3339 dengan offset zona klinik. */
  jadwalkan(id: string, mulai: string): Promise<Hasil<HasilJadwal>>;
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
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatPesanan(503, null);
    }
    if (!r.response.ok) return galatPesanan(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (status, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-orders", {
          params: { query: { limit: 20, ...(status === undefined ? {} : { status }), ...(cursor === undefined ? {} : { cursor }) } },
        }),
        (r) => bacaHalaman<PesananKorporat>(r.data),
      ),
    detail: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-orders/{corporate_order_id}", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as DetailPesananKorporat,
      ),
    jadwalkan: (id, mulai) =>
      kerjakan(
        c.PUT("/backoffice/v1/corporate-orders/{corporate_order_id}/schedule", {
          params: { path: { corporate_order_id: id } },
          body: { starts_at: mulai },
        }),
        (r) => bacaData(r.data) as HasilJadwal,
      ),
  };
}
