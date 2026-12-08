import { RC, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";

type S = BackofficeComponents["schemas"];

export type InvoiceKorporat = S["BackofficeInvoiceSummaryDto"];
export type AlasanBatal = S["InvoiceCancelReasonDto"];
export type HasilPengganti = S["InvoiceReplacementDto"];
/** Saringan status daftar (`?status`, tampilan UP-80; Terbit yang melewati jatuh tempo dihitung `overdue`). */
export type SaringanStatusInvoice = "issued" | "paid" | "overdue" | "cancelled";

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

export interface Halaman {
  readonly items: readonly InvoiceKorporat[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

/** Kode 409 pembatalan + pengganti (docs/05-response-codes.md). */
export const KODE_STATUS_BERUBAH = RC.konflikStatus;
export const KODE_PENAGIHAN_BELUM_AKTIF = RC.penagihanBelumAktif;
export const KODE_PERUSAHAAN_DIHAPUS = RC.invoicePerusahaanDihapus;

/** Teks per kode, dipilih dari kode (bukan dari isi respons mentah). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [KODE_STATUS_BERUBAH]: "Invoice ini sudah tidak dapat dibatalkan (status berubah, misalnya sudah dibatalkan atau lunas). Muat ulang daftar.",
  [KODE_PENAGIHAN_BELUM_AKTIF]: "Penagihan korporat belum aktif (rekening tujuan belum dikonfigurasi), sehingga invoice pengganti belum dapat diterbitkan.",
  [KODE_PERUSAHAAN_DIHAPUS]: "Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Menu ini hanya untuk sub-peran Keuangan.",
  404: "Invoice tidak ditemukan.",
  422: "Isian tidak valid. Pilih alasan pembatalan lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatInvoice(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface KlienInvoice {
  /** Invoice B2B semua perusahaan, terbaru dulu (TD-441); tanpa NPWP, alamat, dan rekening. */
  daftar(cursor?: string, status?: SaringanStatusInvoice): Promise<Hasil<Halaman>>;
  /** Membatalkan invoice dan menerbitkan penggantinya dalam satu transaksi (US-1909 AC2). */
  ganti(id: string, alasan: AlasanBatal): Promise<Hasil<HasilPengganti>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienInvoice(csrfToken: string, opsi: OpsiKlien = {}): KlienInvoice {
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
      return galatInvoice(503, null);
    }
    if (!r.response.ok) return galatInvoice(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (cursor, status) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-invoices", {
          params: { query: { limit: 20, ...(cursor === undefined ? {} : { cursor }), ...(status === undefined ? {} : { status }) } },
        }),
        (r) => bacaHalaman<InvoiceKorporat>(r.data),
      ),
    ganti: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement", {
          params: { path: { b2b_invoice_id: id } },
          body: { reason_code: alasan },
        }),
        (r) => bacaData(r.data) as HasilPengganti,
      ),
  };
}
