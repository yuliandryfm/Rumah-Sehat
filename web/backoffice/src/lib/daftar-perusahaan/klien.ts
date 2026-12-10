import { createBackofficeClient, RC, bacaData, bacaGalat, bacaHalaman } from "@rs/api-client";
import { BASIS_BFF, type Gagal, type Hasil, type OpsiKlien } from "../verifikasi/klien.ts";
import type { DaftarHr, RingkasanPerusahaan, Saringan } from "./model.ts";

export type { Gagal, Hasil };

export const KODE_CSRF_DITOLAK = RC.csrfDitolak;

const PESAN_KODE: Record<string, string> = {
  [RC.csrfDitolak]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Akun Anda tidak memiliki sub-peran Verifikator.",
  404: "Perusahaan tidak ditemukan atau sudah dihapus. Muat ulang daftar.",
  422: "Saringan tidak valid. Teks pencarian paling banyak 100 karakter.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Teks dipilih dari kode respons, bukan dari isi respons mentah (isi galat tidak pernah ditampilkan atau dicatat). */
export function galatDaftarPerusahaan(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface HalamanPerusahaan {
  readonly items: readonly RingkasanPerusahaan[];
  readonly hasMore: boolean;
  readonly nextCursor: string | null;
}

export interface KlienDaftarPerusahaan {
  /** Satu halaman daftar perusahaan (terbaru dulu) menurut saringan; tanpa audit (data badan usaha saja). */
  daftar(saringan: Saringan, cursor?: string): Promise<Hasil<HalamanPerusahaan>>;
  /** Anggota HR satu perusahaan (email tersamar); pembukaan dicatat E-05 di server. */
  daftarHr(idPerusahaan: string): Promise<Hasil<DaftarHr>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienDaftarPerusahaan(csrfToken: string, opsi: OpsiKlien = {}): KlienDaftarPerusahaan {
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
      return galatDaftarPerusahaan(503, null);
    }
    if (!r.response.ok) return galatDaftarPerusahaan(r.response.status, r.error);
    return { ok: true, data: ambil(r) };
  };
  return {
    daftar: (s, cursor) => {
      const q = s.q.trim();
      return kerjakan(
        c.GET("/backoffice/v1/corporate-client-summaries", {
          params: {
            query: {
              limit: 20,
              ...(s.status === "" ? {} : { status: s.status }),
              ...(q === "" ? {} : { q }),
              ...(cursor === undefined ? {} : { cursor }),
            },
          },
        }),
        (r) => bacaHalaman<RingkasanPerusahaan>(r.data),
      );
    },
    daftarHr: (id) =>
      kerjakan(
        c.GET("/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members", { params: { path: { corporate_client_id: id } } }),
        (r) => bacaData(r.data) as DaftarHr,
      ),
  };
}
