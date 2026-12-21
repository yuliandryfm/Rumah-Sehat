import { bacaData, bacaHalaman, createKorporatClient, type HalamanApi, type KorporatComponents } from "@rs/api-client";
import { BASIS_BFF, galat, type Gagal, type Hasil, type OpsiKlien } from "../hr/klien.ts";

type S = KorporatComponents["schemas"];

export type RingkasanInvoice = S["CorporateInvoiceSummaryDto"];
export type DetailInvoice = S["CorporateInvoiceDetailDto"];
export type BarisInvoice = S["CorporateInvoiceLineDto"];
export type PenerbitInvoice = S["CorporateInvoiceIssuerDto"];
export type RincianInvoice = S["CorporateInvoiceBreakdownDto"];
export type PilihanBayar = S["CorporateInvoicePaymentOptionsDto"];
export type MetodeBayar = S["CorporatePaymentMethodDto"];
export type PercobaanBayar = S["CorporatePaymentAttemptDto"];
export type InstruksiBayar = S["CorporatePaymentInstructionDto"];
export type SimulasiBayar = S["CorporatePaymentSimulationDto"];
/** Hasil pilihan pengguna demo di halaman bayar tiruan (KEPUTUSAN-1773). */
export type HasilSimulasi = S["CorporatePaymentSimulationOutcomeDto"];

export type { Gagal, Hasil, HalamanApi };

/** Berkas unduhan invoice: isi PDF dan nama berkas dari server (`Content-Disposition`). */
export interface BerkasInvoice {
  readonly isi: Blob;
  readonly namaBerkas: string;
}

/** Jumlah invoice per halaman daftar (server: bawaan 20, maksimum 100). */
export const UKURAN_HALAMAN = 20;

export interface KlienTagihan {
  /** Invoice perusahaan sesi, terbaru dulu; `cursor` = `nextCursor` halaman sebelumnya (KR-27). */
  daftar(cursor?: string): Promise<Hasil<HalamanApi<RingkasanInvoice>>>;
  /** Detail invoice dengan ID atau nomornya. Invoice perusahaan lain dijawab sama dengan yang tidak ada (404, US-1909 AC4). */
  detail(rujukan: string): Promise<Hasil<DetailInvoice>>;
  /** PDF invoice (US-1909 AC3); server mencatat unduhan (E-12) sebelum berkas dikirim. */
  unduh(rujukan: string): Promise<Hasil<BerkasInvoice>>;
  /** Metode pembayaran gateway beserta biaya dan nominal dari server, serta percobaan terakhir (US-1921 AC1-AC3). */
  pilihanBayar(rujukan: string): Promise<Hasil<PilihanBayar>>;
  /**
   * Membuat instruksi pembayaran DOKU (US-1921 AC2-AC9). `kunci` = UUID per tindakan "Bayar": kiriman ulang dengan kunci
   * sama tidak membuat instruksi kedua. `menggantikan` = ID percobaan aktif yang diganti (ganti metode selama belum
   * dibayar, owner 2026-12-18): server membatalkan instruksi itu di transaksi yang sama.
   */
  bayar(rujukan: string, metode: MetodeBayar, kunci: string, menggantikan?: string): Promise<Hasil<InstruksiBayar>>;
  /** Mengambil ulang tautan instruksi aktif (US-1921 AC6). */
  lanjutkan(rujukan: string): Promise<Hasil<InstruksiBayar>>;
  /** SIMULASI (demo, KEPUTUSAN-1773): rincian halaman bayar tiruan; di luar mode simulasi server menjawab 404. */
  simulasi(referensi: string): Promise<Hasil<SimulasiBayar>>;
  /** SIMULASI: menjalankan hasil pembayaran pilihan pengguna demo lewat jalur notifikasi server yang sama. */
  hasilSimulasi(referensi: string, hasil: HasilSimulasi): Promise<Hasil<SimulasiBayar>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Nama berkas dari `Content-Disposition` (`attachment; filename="invoice-IV-....pdf"`); bentuk lain = nama bawaan. */
export function namaBerkasDari(disposisi: string | null, cadangan: string): string {
  const m = /filename="([A-Za-z0-9._-]{1,100})"/.exec(disposisi ?? "");
  return m?.[1] ?? cadangan;
}

/**
 * Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). Unduhan memakai
 * `fetch` biasa (bukan tautan `<a href>`), karena BFF mewajibkan header CSRF juga untuk GET.
 */
export function buatKlienTagihan(csrfToken: string, opsi: OpsiKlien = {}): KlienTagihan {
  const fetchBff = opsi.fetch;
  const basis = opsi.basis ?? BASIS_BFF;
  const c = createKorporatClient({
    baseUrl: basis,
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
        c.GET("/v1/corporate/invoices", {
          params: { query: { limit: UKURAN_HALAMAN, ...(cursor === undefined ? {} : { cursor }) } },
        }),
        (r) => bacaHalaman<RingkasanInvoice>(r.data),
      ),
    detail: (rujukan) =>
      kerjakan(c.GET("/v1/corporate/invoices/{b2b_invoice_id}", { params: { path: { b2b_invoice_id: rujukan } } }), (r) => bacaData(r.data) as DetailInvoice),
    pilihanBayar: (rujukan) =>
      kerjakan(
        c.GET("/v1/corporate/invoices/{b2b_invoice_id}/payment-options", { params: { path: { b2b_invoice_id: rujukan } } }),
        (r) => bacaData(r.data) as PilihanBayar,
      ),
    bayar: (rujukan, metode, kunci, menggantikan) =>
      kerjakan(
        c.POST("/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts", {
          params: { path: { b2b_invoice_id: rujukan } },
          body: {
            idempotency_key: kunci,
            method_code: metode.method_code,
            payment_method_fee_id: metode.payment_method_fee_id,
            fee_idr: metode.fee_idr,
            ...(menggantikan === undefined ? {} : { replaces_b2b_payment_attempt_id: menggantikan }),
          },
        }),
        (r) => bacaData(r.data) as InstruksiBayar,
      ),
    lanjutkan: (rujukan) =>
      kerjakan(
        c.POST("/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes", { params: { path: { b2b_invoice_id: rujukan } } }),
        (r) => bacaData(r.data) as InstruksiBayar,
      ),
    simulasi: (referensi) =>
      kerjakan(
        c.GET("/v1/corporate/payment-simulations/{gateway_order_ref}", { params: { path: { gateway_order_ref: referensi } } }),
        (r) => bacaData(r.data) as SimulasiBayar,
      ),
    hasilSimulasi: (referensi, hasil) =>
      kerjakan(
        c.POST("/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes", {
          params: { path: { gateway_order_ref: referensi } },
          body: { outcome: hasil },
        }),
        (r) => bacaData(r.data) as SimulasiBayar,
      ),
    unduh: async (rujukan) => {
      const f = fetchBff ?? fetch;
      let r: Response;
      try {
        r = await f(
          new Request(new URL(`${basis}/v1/corporate/invoices/${encodeURIComponent(rujukan)}/document`, location.origin), {
            headers: { "x-csrf-token": csrfToken, accept: "application/pdf" },
          }),
        );
      } catch {
        return galat(503, null);
      }
      if (!r.ok) {
        const badan: unknown = await r.json().catch(() => null);
        return galat(r.status, badan);
      }
      const jenis = r.headers.get("content-type") ?? "";
      if (!jenis.startsWith("application/pdf")) return galat(502, null);
      return {
        ok: true,
        data: {
          isi: await r.blob(),
          namaBerkas: namaBerkasDari(r.headers.get("content-disposition"), "invoice.pdf"),
        },
      };
    },
  };
}
