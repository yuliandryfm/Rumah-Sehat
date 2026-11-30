import { createBackofficeClient } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import { queryDariFilter, type DetailAudit, type FilterAudit, type ItemAudit, type StatusSinkron } from "./model.ts";

export type { Gagal, Hasil };

/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan soal sub-peran. */
export const KODE_CSRF_DITOLAK = "4030101";

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Akun Anda bukan Auditor atau Super Admin, jadi tidak dapat membuka Audit Log.",
  404: "Event tidak ditemukan.",
  422: "Filter tidak valid. Periksa isian waktu, ID, dan alamat IP lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Database audit sedang tidak tersedia. Coba lagi nanti.",
};

/**
 * Galat dari envelope RFC 9457 (ADR-023). Teks dipilih dari kode dan status, bukan dari isi respons mentah, dan isi
 * galat tidak pernah dicatat ke console (isi audit log memuat ID aktor dan subjek data).
 */
export function galatAudit(status: number, badan: unknown): Gagal {
  const b = (typeof badan === "object" && badan !== null ? badan : {}) as { response_code?: unknown };
  const kode = typeof b.response_code === "string" ? b.response_code : null;
  const pesan =
    kode === KODE_CSRF_DITOLAK
      ? "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi."
      : (PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.");
  return { ok: false, status, kode, pesan };
}

/** Berkas CSV hasil ekspor (US-1503): nama dari `Content-Disposition` server, isi apa adanya. */
export interface BerkasEkspor {
  readonly nama: string;
  readonly isi: Blob;
}

const NAMA_BERKAS = /filename="([A-Za-z0-9._-]{1,100})"/;
const NAMA_BAWAAN = "audit-log.csv";
/** 422 pada ekspor: filter salah, atau hasil melebihi batas baris satu ekspor (server tidak memotong diam-diam). */
const PESAN_EKSPOR_TERLALU_BANYAK = "Ekspor ditolak: filter tidak valid atau hasilnya terlalu banyak untuk satu berkas. Persempit filter (misalnya rentang waktu) lalu coba lagi.";

export interface HalamanAudit {
  readonly items: readonly ItemAudit[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

/**
 * Klien hanya-baca: tidak ada metode ubah atau hapus audit log (US-1504 AC1). `bolehEkspor` dan `ekspor` khusus
 * Auditor (US-1503): akun lain mendapat 403 dari API dan tombol ekspor tidak tampil.
 */
export interface KlienAudit {
  /** Hak ekspor akun ini (`200` hanya untuk Auditor; Super Admin dan sub-peran lain `403`). */
  bolehEkspor(): Promise<Hasil<boolean>>;
  /** CSV hasil filter (event E-12 dicatat server sebelum berkas dikirim). */
  ekspor(filter: FilterAudit): Promise<Hasil<BerkasEkspor>>;
  daftar(filter: FilterAudit, cursor?: string): Promise<Hasil<HalamanAudit>>;
  detail(id: string): Promise<Hasil<DetailAudit>>;
  sinkron(): Promise<Hasil<StatusSinkron>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienAudit(csrfToken: string, opsi: OpsiKlien = {}): KlienAudit {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (data: unknown, r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatAudit(503, null);
    }
    if (!r.response.ok) return galatAudit(r.response.status, r.error);
    const amplop = (typeof r.data === "object" && r.data !== null ? r.data : {}) as { data?: unknown };
    return { ok: true, data: ambil(amplop.data, r) };
  };
  return {
    bolehEkspor: () => kerjakan(c.GET("/backoffice/v1/audit-export/access"), () => true),
    ekspor: async (filter) => {
      let r: Respons;
      try {
        r = await c.GET("/backoffice/v1/audit-export", { params: { query: queryDariFilter(filter) }, parseAs: "blob" });
      } catch {
        return galatAudit(503, null);
      }
      if (!r.response.ok) {
        // Pada galat, badan envelope JSON (bukan blob) dibaca hanya untuk kodenya.
        const g = galatAudit(r.response.status, r.error);
        return r.response.status === 422 ? { ...g, pesan: PESAN_EKSPOR_TERLALU_BANYAK } : g;
      }
      const nama = NAMA_BERKAS.exec(r.response.headers.get("content-disposition") ?? "")?.[1] ?? NAMA_BAWAAN;
      return { ok: true, data: { nama, isi: r.data as Blob } };
    },
    daftar: (filter, cursor) =>
      kerjakan(
        c.GET("/backoffice/v1/audit-events", {
          params: {
            query: {
              ...queryDariFilter(filter),
              limit: 20,
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (d, r) => {
          const meta = (r.data as { meta?: { has_more: boolean; next_cursor?: string | null } }).meta ?? { has_more: false };
          return { items: (d ?? []) as ItemAudit[], hasMore: meta.has_more, nextCursor: meta.next_cursor ?? null };
        },
      ),
    detail: (id) => kerjakan(c.GET("/backoffice/v1/audit-events/{event_id}", { params: { path: { event_id: id } } }), (d) => d as DetailAudit),
    sinkron: () => kerjakan(c.GET("/backoffice/v1/audit-sync-status"), (d) => d as StatusSinkron),
  };
}
