import { bacaData, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";

type S = BackofficeComponents["schemas"];

export type RingkasanAntreanApi = S["StaffWorkQueueSummaryDto"];
export type AntreanApi = S["StaffWorkQueueDto"];
export type KodeAntrean = S["StaffWorkQueueCode"];
export type KeputusanApi = S["StaffDecisionSummaryDto"];
export type InvoiceTerlambatApi = S["OverdueInvoiceSummaryDto"];
export type ItemInvoiceTerlambat = S["OverdueInvoiceItemDto"];

export type HasilRingkas<T> = { readonly ok: true; readonly data: T } | { readonly ok: false };

export interface KlienRingkasanBeranda {
  /** `GET /backoffice/v1/work-queue-summary`: jumlah persis dan tertua menunggu per antrean yang boleh dibuka pemanggil. */
  antrean(): Promise<HasilRingkas<RingkasanAntreanApi>>;
  /** `GET /backoffice/v1/me/decision-summary`: keputusan pemanggil 7 hari per hari WIB. */
  keputusan(): Promise<HasilRingkas<KeputusanApi>>;
  /** `GET /backoffice/v1/overdue-invoice-summary`: Keuangan dan Super Admin, paling banyak 5 item. */
  invoiceTerlambat(): Promise<HasilRingkas<InvoiceTerlambatApi>>;
}

interface Respons {
  readonly data?: unknown;
  readonly response: Response;
}

const adalahObjek = (x: unknown): x is object => typeof x === "object" && x !== null;
const adalahAngka = (x: unknown): x is number => typeof x === "number" && Number.isFinite(x);
const ambil = (o: object, k: string): unknown => (o as Record<string, unknown>)[k];
const daftar = (o: object, k: string): readonly unknown[] | null => {
  const v = ambil(o, k);
  return Array.isArray(v) ? (v as unknown[]) : null;
};

/** Bentuk respons divalidasi ringan: badan yang tidak sesuai kontrak dianggap gagal (kartu tampil galat, bukan angka karangan). */
function sahAntrean(d: unknown): d is RingkasanAntreanApi {
  if (!adalahObjek(d)) return false;
  const q = daftar(d, "queues");
  if (q === null) return false;
  return q.every((x) => {
    if (!adalahObjek(x)) return false;
    const n = ambil(x, "waiting_count");
    return typeof ambil(x, "queue") === "string" && adalahAngka(n) && n >= 0;
  });
}
function sahKeputusan(d: unknown): d is KeputusanApi {
  if (!adalahObjek(d) || !adalahAngka(ambil(d, "total"))) return false;
  const tanggal = daftar(d, "dates");
  const harian = daftar(d, "daily_totals");
  const seri = daftar(d, "series");
  return (
    tanggal !== null &&
    harian !== null &&
    seri !== null &&
    tanggal.every((t) => typeof t === "string") &&
    harian.every(adalahAngka) &&
    harian.length === tanggal.length &&
    seri.every((x) => adalahObjek(x) && typeof ambil(x, "decision_type") === "string" && adalahAngka(ambil(x, "total")) && daftar(x, "daily_counts") !== null)
  );
}
function sahInvoice(d: unknown): d is InvoiceTerlambatApi {
  return adalahObjek(d) && adalahAngka(ambil(d, "overdue_count")) && adalahAngka(ambil(d, "overdue_total_idr")) && daftar(d, "items") !== null;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token`. Galat apa pun menjadi `{ ok: false }`, isi galat tidak dipakai. */
export function buatKlienRingkasanBeranda(csrfToken: string, opsi: OpsiKlien = {}): KlienRingkasanBeranda {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T,>(p: Promise<Respons>, sah: (d: unknown) => d is T): Promise<HasilRingkas<T>> => {
    try {
      const r = await p;
      if (!r.response.ok) return { ok: false };
      const d = bacaData(r.data);
      return sah(d) ? { ok: true, data: d } : { ok: false };
    } catch {
      return { ok: false };
    }
  };
  return {
    antrean: () => kerjakan(c.GET("/backoffice/v1/work-queue-summary"), sahAntrean),
    keputusan: () => kerjakan(c.GET("/backoffice/v1/me/decision-summary"), sahKeputusan),
    invoiceTerlambat: () => kerjakan(c.GET("/backoffice/v1/overdue-invoice-summary"), sahInvoice),
  };
}
