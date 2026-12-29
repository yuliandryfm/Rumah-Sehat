import { RC, bacaData, bacaGalat, bacaItems, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type PutaranRekonsiliasi = S["ReconciliationRunDto"];
export type DetailRekonsiliasi = S["ReconciliationRunDetailDto"];
export type ItemRekonsiliasi = S["ReconciliationItemDto"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Teks per kode, dipilih dari kode (bukan dari isi respons mentah). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.pembayaranBelumSiap]:
    "Pembayaran lewat payment gateway belum dikonfigurasi di server ini, jadi tidak ada yang dapat direkonsiliasi. Tidak ada putaran yang dicatat.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Keuangan.",
  404: "Putaran rekonsiliasi tidak ditemukan.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatRekonsiliasi(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface KlienRekonsiliasi {
  /** Putaran terbaru dulu (paling banyak 60). */
  daftar(): Promise<Hasil<readonly PutaranRekonsiliasi[]>>;
  detail(id: string): Promise<Hasil<DetailRekonsiliasi>>;
  /** Menjalankan rekonsiliasi hari ini sekarang (US-1924). */
  jalankan(): Promise<Hasil<DetailRekonsiliasi>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienRekonsiliasi(csrfToken: string, opsi: OpsiKlien = {}): KlienRekonsiliasi {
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
      return galatRekonsiliasi(503, null);
    }
    if (!r.response.ok) return galatRekonsiliasi(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: () =>
      kerjakan(c.GET("/backoffice/v1/corporate-payment-reconciliations"), (r) => bacaItems(r.data) as readonly PutaranRekonsiliasi[]),
    detail: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-payment-reconciliations/{reconciliation_run_id}", { params: { path: { reconciliation_run_id: id } } }),
        (r) => bacaData(r.data) as DetailRekonsiliasi,
      ),
    jalankan: () => kerjakan(c.POST("/backoffice/v1/corporate-payment-reconciliations"), (r) => bacaData(r.data) as DetailRekonsiliasi),
  };
}
