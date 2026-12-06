import { createKorporatClient, bacaData, bacaHalaman, type HalamanApi, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type RingkasanPesanan = S["CorporateOrderSummaryDto"];
export type DetailPesanan = S["CorporateOrderDetailDto"];
export type StatusPesanan = S["CorporateOrderStatusDto"];
export type LokasiPesanan = S["CorporateOrderLocationDto"];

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
  return {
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
