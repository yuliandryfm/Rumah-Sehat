import { RC, bacaGalat, bacaHalaman, createBackofficeClient, type BackofficeComponents } from "@rs/api-client";
import { BASIS_BFF, type OpsiKlien } from "../verifikasi/klien.ts";
import type { KodeKasus } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

type S = BackofficeComponents["schemas"];

export type DanaRefund = S["RefundQueueItemDto"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Satu halaman antrean. `berikutnya` = cursor halaman berikutnya, `null` bila sudah habis. */
export interface HalamanAntrean {
  readonly item: readonly DanaRefund[];
  readonly berikutnya: string | null;
}

/** Teks per kode, dipilih dari kode (bukan dari isi respons mentah). */
const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Menu ini hanya untuk sub-peran Keuangan.",
  422: "Saringan tidak valid. Muat ulang halaman lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galatRefund(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

/** Ukuran halaman antrean di layar. */
export const UKURAN_HALAMAN = 20;

export interface KlienRefund {
  /** Dana terbaru dulu; `kasus` kosong = semua kasus; `cursor` dari halaman sebelumnya. */
  daftar(kasus: KodeKasus | null, cursor: string | null): Promise<Hasil<HalamanAntrean>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienRefund(csrfToken: string, opsi: OpsiKlien = {}): KlienRefund {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  return {
    daftar: async (kasus, cursor) => {
      let r: Respons;
      try {
        r = await c.GET("/backoffice/v1/patient-refund-queue", {
          params: {
            query: {
              limit: UKURAN_HALAMAN,
              ...(kasus === null ? {} : { refund_case: kasus }),
              ...(cursor === null ? {} : { cursor }),
            },
          },
        });
      } catch {
        return galatRefund(503, null);
      }
      if (!r.response.ok) return galatRefund(r.response.status, r.error);
      const h = bacaHalaman<DanaRefund>(r.data);
      return { ok: true, data: { item: h.items, berikutnya: h.hasMore ? h.nextCursor : null } };
    },
  };
}
