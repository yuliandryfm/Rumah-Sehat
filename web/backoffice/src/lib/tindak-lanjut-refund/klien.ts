import { RC, bacaData, bacaGalat, bacaHalaman, createBackofficeClient, type BackofficeComponents, type GalatIsianApi } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import { PESAN_MIRIP_REKENING, type SaringanKewajiban } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type RefundTindakLanjut = S["RefundActionItemDto"];
export type HasilRefund = S["RefundFinanceResultDto"];
export type KewajibanRekanan = S["PartnerObligationItemDto"];
export type HasilKewajiban = S["PartnerObligationResultDto"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
  /** Galat per isian dari server (`metadata.errors`), pesan sudah dipilih dari kode isian bila dikenal. */
  readonly isian: readonly GalatIsianApi[];
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Satu halaman. `berikutnya` = cursor halaman berikutnya, `null` bila sudah habis. */
export interface HalamanTindakLanjut<T> {
  readonly item: readonly T[];
  readonly berikutnya: string | null;
}

/** Teks per kode (docs/05-response-codes.md), dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
  [RC.konflikStatus]: "Status data ini sudah berubah, misalnya sudah ditindaklanjuti Keuangan lain. Daftar dimuat ulang; periksa statusnya yang terbaru.",
  [RC.refundSudahDikirimPenyedia]:
    "Refund ini sudah pernah dikirim ke payment gateway, jadi tidak dapat dicatat sebagai transfer manual. Tunggu status dari payment gateway supaya dana tidak dikembalikan dua kali.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Keuangan.",
  404: "Data tidak ditemukan. Muat ulang daftar.",
  422: "Isian tidak valid. Periksa isian yang ditandai.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks per kode galat isian; kode lain memakai pesan server (sudah berbahasa Indonesia, ADR-034). */
const PESAN_ISIAN: Record<string, string> = {
  account_number_like: PESAN_MIRIP_REKENING,
  amount_mismatch: "Nominal transfer harus sama dengan nominal refund. Muat ulang daftar bila nominalnya berubah.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah dicatat; teks dipilih dari kode. */
export function galatTindakLanjut(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const pesan = (g.kode === null ? undefined : PESAN_KODE[g.kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  const isian = g.errors.map((e) => ({ ...e, message: PESAN_ISIAN[e.code] ?? e.message }));
  return { ok: false, status, kode: g.kode, pesan, isian };
}

/** Pesan galat isian pertama untuk `field`, bila ada. */
export function galatIsian(g: Gagal | null, field: string): string | undefined {
  return g?.isian.find((e) => e.field === field)?.message;
}

/** Ukuran halaman di layar. */
export const UKURAN_HALAMAN = 20;

export interface KlienTindakLanjut {
  /** Refund Gagal dan/atau Perlu dicek, paling lama dulu; `status` kosong = keduanya. */
  daftarRefund(status: "failed" | "needs_review" | null, cursor: string | null): Promise<Hasil<HalamanTindakLanjut<RefundTindakLanjut>>>;
  /** Proses ulang refund Gagal (US-808 AC2). */
  kirimUlang(refundId: string): Promise<Hasil<HasilRefund>>;
  /** Catat refund Perlu dicek yang sudah ditransfer manual (nominal = nominal refund). */
  catatTransfer(refundId: string, rujukan: string, nominal: number): Promise<Hasil<HasilRefund>>;
  /** Kewajiban rekanan per status, paling lama dulu. */
  daftarKewajiban(status: SaringanKewajiban, cursor: string | null): Promise<Hasil<HalamanTindakLanjut<KewajibanRekanan>>>;
  /** Tandai kewajiban rekanan Selesai dengan rujukan bukti (US-808 AC5). */
  tandaiLunas(kewajibanId: string, rujukan: string): Promise<Hasil<HasilKewajiban>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienTindakLanjut(csrfToken: string, opsi: OpsiKlien = {}): KlienTindakLanjut {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });

  async function halaman<T>(panggil: () => Promise<Respons>): Promise<Hasil<HalamanTindakLanjut<T>>> {
    let r: Respons;
    try {
      r = await panggil();
    } catch {
      return galatTindakLanjut(503, null);
    }
    if (!r.response.ok) return galatTindakLanjut(r.response.status, r.error);
    const h = bacaHalaman<T>(r.data);
    return { ok: true, data: { item: h.items, berikutnya: h.hasMore ? h.nextCursor : null } };
  }

  async function satu<T>(panggil: () => Promise<Respons>): Promise<Hasil<T>> {
    let r: Respons;
    try {
      r = await panggil();
    } catch {
      return galatTindakLanjut(503, null);
    }
    if (!r.response.ok) return galatTindakLanjut(r.response.status, r.error);
    return { ok: true, data: bacaData(r.data) as T };
  }

  return {
    daftarRefund: (status, cursor) =>
      halaman<RefundTindakLanjut>(() =>
        c.GET("/backoffice/v1/refunds", {
          params: { query: { limit: UKURAN_HALAMAN, ...(status === null ? {} : { status }), ...(cursor === null ? {} : { cursor }) } },
        }),
      ),
    kirimUlang: (refundId) => satu<HasilRefund>(() => c.POST("/backoffice/v1/refunds/{refund_id}/requeue", { params: { path: { refund_id: refundId } } })),
    catatTransfer: (refundId, rujukan, nominal) =>
      satu<HasilRefund>(() =>
        c.POST("/backoffice/v1/refunds/{refund_id}/manual-transfer", {
          params: { path: { refund_id: refundId } },
          body: { evidence_reference: rujukan, transferred_amount_idr: nominal },
        }),
      ),
    daftarKewajiban: (status, cursor) =>
      halaman<KewajibanRekanan>(() =>
        c.GET("/backoffice/v1/partner-obligations", {
          params: { query: { limit: UKURAN_HALAMAN, status, ...(cursor === null ? {} : { cursor }) } },
        }),
      ),
    tandaiLunas: (kewajibanId, rujukan) =>
      satu<HasilKewajiban>(() =>
        c.POST("/backoffice/v1/partner-obligations/{partner_obligation_id}/settlement", {
          params: { path: { partner_obligation_id: kewajibanId } },
          body: { evidence_reference: rujukan },
        }),
      ),
  };
}
