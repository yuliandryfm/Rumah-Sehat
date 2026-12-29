import { RC, bacaData, bacaGalat, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

/** Nomor faktur pajak klinik beserta status berlaku/dibalik (US-1926 AC4). */
export type FakturPajak = S["TaxInvoiceRefDto"];

export interface GalatIsianFaktur {
  readonly field: string;
  readonly message: string;
}

export interface GagalFaktur {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  readonly isian: readonly GalatIsianFaktur[];
}
export type HasilFaktur<T> = { readonly ok: true; readonly data: T } | GagalFaktur;

/** Aksi yang memilih teks `3005` (konflik status berbeda arti untuk catat dan batalkan). */
export type AksiFaktur = "catat" | "balik";

const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.fakturPajakMasihBerlaku]: "Invoice ini sudah punya nomor faktur pajak yang berlaku. Batalkan nomor itu dulu sebelum mencatat nomor baru.",
};

const PESAN_KONFLIK: Record<AksiFaktur, string> = {
  catat: "Nomor faktur pajak hanya dapat dicatat setelah invoice Lunas. Muat ulang halaman untuk melihat status terbaru.",
  balik: "Nomor ini sudah dibatalkan. Muat ulang halaman untuk melihat riwayat terbaru.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Nomor faktur pajak hanya dapat dicatat sub-peran Keuangan.",
  404: "Invoice atau nomor faktur pajak tidak ditemukan. Muat ulang halaman.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034), teks dipilih dari kode; pesan isian dari server. Isi mentah tidak ditampilkan. */
export function galatFaktur(aksi: AksiFaktur, status: number, badan: unknown): GagalFaktur {
  const g = bacaGalat(badan);
  const dariKode = g.kode === RC.konflikStatus ? PESAN_KONFLIK[aksi] : g.kode === null ? undefined : PESAN_KODE[g.kode];
  const pesan = dariKode ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode: g.kode, pesan, isian: g.errors };
}

export interface KlienFaktur {
  /** Mencatat nomor faktur pajak klinik atas invoice Lunas (US-1926 AC4). */
  catat(invoiceId: string, nomor: string, tanggal: string): Promise<HasilFaktur<FakturPajak>>;
  /** Membatalkan nomor yang berlaku lewat baris pembalik (koreksi; catatan lama tetap tersimpan). */
  balik(invoiceId: string, fakturId: string): Promise<HasilFaktur<FakturPajak>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienFaktur(csrfToken: string, opsi: OpsiKlien = {}): KlienFaktur {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async (aksi: AksiFaktur, p: Promise<Respons>): Promise<HasilFaktur<FakturPajak>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatFaktur(aksi, 503, null);
    }
    if (!r.response.ok) return galatFaktur(aksi, r.response.status, r.error);
    return { ok: true, data: bacaData(r.data) as FakturPajak };
  };
  return {
    catat: (invoiceId, nomor, tanggal) =>
      kerjakan(
        "catat",
        c.POST("/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs", {
          params: { path: { b2b_invoice_id: invoiceId } },
          body: { tax_invoice_number: nomor, tax_invoice_date: tanggal },
        }),
      ),
    balik: (invoiceId, fakturId) =>
      kerjakan(
        "balik",
        c.POST("/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs/{tax_invoice_ref_id}/reversal", {
          params: { path: { b2b_invoice_id: invoiceId, tax_invoice_ref_id: fakturId } },
        }),
      ),
  };
}

/** Nomor faktur yang diterima server: 1-64 karakter huruf/angka ASCII, titik, tanda hubung, garis miring (PT-73). */
export const POLA_NOMOR_FAKTUR = /^[0-9A-Za-z./-]{1,64}$/;
