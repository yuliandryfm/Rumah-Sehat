import {
  RC,
  bacaData,
  bacaGalat,
  bacaHalaman,
  createKorporatClient,
  pesanPerIsian,
  type HalamanApi,
  type KorporatComponents,
} from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type RingkasanPesanan = S["CorporateOrderSummaryDto"];
export type DetailPesanan = S["CorporateOrderDetailDto"];
export type StatusPesanan = S["CorporateOrderStatusDto"];
export type LokasiPesanan = S["CorporateOrderLocationDto"];
export type HargaTerkunci = S["CorporateOrderLockedPriceDto"];
export type InvoicePesanan = S["CorporateOrderInvoiceDto"];
export type StatusInvoice = S["CorporateInvoiceStatusDto"];
export type RingkasanHarga = S["CorporateOrderQuoteDto"];
export type IsianPesanan = S["CorporateOrderQuoteRequest"];

/** Galat ringkasan/konfirmasi: galat umum ditambah pesan per isian dari server (`errors[]`, ADR-034). */
export interface GagalPesanan extends Gagal {
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilPesanan<T> = { readonly ok: true; readonly data: T } | GagalPesanan;

/** Hasil konfirmasi: `baru` = pesanan dibuat (201); `false` = kiriman ulang yang mengembalikan pesanan yang sama (200, KU-05). */
export interface HasilKonfirmasi {
  readonly pesanan: DetailPesanan;
  readonly baru: boolean;
}

/** Kode 409 ringkasan/konfirmasi pesanan (docs/05-response-codes.md). */
export const KODE_MELEBIHI_MAKSIMAL = RC.pesananMelebihiMaksimal;
export const KODE_TARIF_PAJAK_BELUM_DIATUR = RC.pesananTarifPajakBelumDiatur;
export const KODE_RINGKASAN_BERUBAH = RC.pesananRingkasanBerubah;
export const KODE_RINGKASAN_SUDAH_DIPAKAI = RC.kunciIdempotensiDipakai;

/** Teks per kode, dipilih dari kode (bukan isi respons mentah). */
const PESAN_KODE_PESANAN: Record<string, string> = {
  [KODE_MELEBIHI_MAKSIMAL]:
    "Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak.",
  [KODE_TARIF_PAJAK_BELUM_DIATUR]: "Pesanan belum dapat dibuat karena tarif pajak belum diatur. Hubungi kami.",
  [KODE_RINGKASAN_BERUBAH]: "Harga atau ketersediaan paket berubah. Tinjau ringkasan terbaru lalu konfirmasi ulang.",
  [KODE_RINGKASAN_SUDAH_DIPAKAI]: "Ringkasan ini sudah dipakai untuk pesanan lain. Lihat ringkasan baru lalu konfirmasi.",
  [RC.konflikStatus]: "Pesanan sedang diproses. Coba lagi sebentar lagi.",
};

const PESAN_STATUS_PESANAN: Record<number, string> = {
  404: "Paket ini tidak tersedia lagi. Pilih paket lain dari katalog.",
  422: "Periksa isian yang ditandai lalu coba lagi.",
};

function galatPesanan(status: number, badan: unknown): GagalPesanan {
  const umum = galat(status, badan);
  const kode = umum.kode;
  const pesan =
    (kode === null ? undefined : PESAN_KODE_PESANAN[kode]) ?? PESAN_STATUS_PESANAN[status] ?? umum.pesan;
  return { ...umum, pesan, isian: status === 422 ? pesanPerIsian(bacaGalat(badan)) : {} };
}

export type { Gagal, Hasil, HalamanApi };

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Jumlah pesanan per halaman daftar (server: bawaan 20, maksimum 100). */
export const UKURAN_HALAMAN = 20;

export interface KlienPesanan {
  /** Pesanan perusahaan sesi, terbaru dulu; `cursor` = `nextCursor` halaman sebelumnya. */
  daftar(cursor?: string): Promise<Hasil<HalamanApi<RingkasanPesanan>>>;
  /** Detail satu pesanan. Pesanan perusahaan lain dijawab server sama dengan yang tidak ada (404, US-1904 AC3). */
  detail(id: string): Promise<Hasil<DetailPesanan>>;
  /** Ringkasan harga dari server (US-1906 AC1); tidak menyimpan apa pun. */
  ringkas(isian: IsianPesanan): Promise<HasilPesanan<RingkasanHarga>>;
  /** Konfirmasi ringkasan yang disetujui (US-1906 AC2-AC4): server menghitung ulang dan mengunci harga. */
  konfirmasi(ringkasan: RingkasanHarga, isian: IsianPesanan): Promise<HasilPesanan<HasilKonfirmasi>>;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienPesanan(csrfToken: string, opsi: OpsiKlien = {}): KlienPesanan {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galat(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  const kirim = async <T>(p: Promise<Respons>, ambil: (r: Respons) => T): Promise<HasilPesanan<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return { ...galat(503, null), isian: {} };
    }
    if (!r.response.ok) return galatPesanan(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    ringkas: (isian) =>
      kirim(c.POST("/v1/corporate/order-quotes", { body: isian }), (r) => bacaData(r.data) as RingkasanHarga),
    konfirmasi: (ringkasan, isian) =>
      kirim(
        c.POST("/v1/corporate/orders", {
          body: { ...isian, quote_id: ringkasan.quote_id, quote_version: ringkasan.quote_version },
        }),
        (r) => ({ pesanan: bacaData(r.data) as DetailPesanan, baru: r.response.status === 201 }),
      ),
    daftar: (cursor) =>
      kerjakan(
        c.GET("/v1/corporate/orders", {
          params: { query: { limit: UKURAN_HALAMAN, ...(cursor === undefined ? {} : { cursor }) } },
        }),
        (r) => bacaHalaman<RingkasanPesanan>(r.data),
      ),
    detail: (id) =>
      kerjakan(
        c.GET("/v1/corporate/orders/{corporate_order_id}", { params: { path: { corporate_order_id: id } } }),
        (r) => bacaData(r.data) as DetailPesanan,
      ),
  };
}
