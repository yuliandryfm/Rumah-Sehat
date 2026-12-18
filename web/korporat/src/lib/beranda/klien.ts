import { bacaData, bacaHalaman, createKorporatClient, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";
import type { RingkasanPesanan } from "../pesanan/klien.ts";

type S = KorporatComponents["schemas"];

/** Kerangka member area HR: perusahaan dan HR pemanggil (`GET /v1/corporate/me`, TD-500). */
export type Saya = S["CorporateMeDto"];
export type StatusPerusahaan = S["CorporateCompanyStatusDto"];
/** Ringkasan Beranda perusahaan Aktif (`GET /v1/corporate/home-summary`, KEPUTUSAN-1439). */
export type RingkasanBeranda = S["CorporateHomeSummaryDto"];
export type InvoiceBelumLunas = S["CorporateHomeInvoiceDto"];
/** Satu jadwal terdekat pesanan Terjadwal (TD-572). */
export type JadwalTerdekat = S["CorporateHomeScheduleDto"];

export type { Gagal, Hasil, RingkasanPesanan };

/** Banyaknya pesanan terbaru di Beranda (batas tampilan; daftar lengkap di menu Pesanan). */
export const JUMLAH_PESANAN_TERBARU = 5;

export interface KlienSaya {
  saya(): Promise<Hasil<Saya>>;
}

export interface KlienBeranda extends KlienSaya {
  ringkasan(): Promise<Hasil<RingkasanBeranda>>;
  /** Pesanan terbaru dari daftar pesanan yang sudah ada (`GET /v1/corporate/orders`, terbaru dulu). */
  pesananTerbaru(): Promise<Hasil<readonly RingkasanPesanan[]>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienBeranda(csrfToken: string, opsi: OpsiKlien = {}): KlienBeranda {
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
    saya: () => kerjakan(c.GET("/v1/corporate/me"), (r) => bacaData(r.data) as Saya),
    ringkasan: () => kerjakan(c.GET("/v1/corporate/home-summary"), (r) => bacaData(r.data) as RingkasanBeranda),
    pesananTerbaru: () =>
      kerjakan(
        c.GET("/v1/corporate/orders", { params: { query: { limit: JUMLAH_PESANAN_TERBARU } } }),
        (r) => bacaHalaman<RingkasanPesanan>(r.data).items,
      ),
  };
}
