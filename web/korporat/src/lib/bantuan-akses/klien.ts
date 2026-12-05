import { bacaData, bacaGalat, createPublicClient, pesanPerIsian } from "@rs/api-client";
import { badanBantuan, type IsianBantuan } from "./model.ts";

export interface GagalBantuan {
  readonly ok: false;
  /** Status HTTP; 0 = gagal terhubung atau batas waktu. */
  readonly status: number;
  readonly pesan: string;
  /** Galat per isian dari 422 (`errors[]`): `field` → pesan server. */
  readonly isian: Readonly<Record<string, string>>;
}
export type HasilBantuan<T> = { readonly ok: true; readonly data: T } | GagalBantuan;

/** Jawaban 202 pengajuan. `message` = satu konstanta server untuk semua cabang (anti-enumerasi, KEPUTUSAN-915). */
export interface DiterimaBantuan {
  readonly message: string | null;
}

/**
 * Pesan per status pengajuan (rancangan A32-T15 §3.1). 404 apa pun = "belum tersedia" (flag
 * `CORPORATE_RECOVERY_ENABLED` mati menjawab `404` `3001`; rute Caddy yang belum terpasang menjawab 404 Next.js
 * bukan envelope): keduanya diperlakukan sama.
 */
const PESAN_AJUKAN: Record<number, string> = {
  404: "Layanan pemulihan akses belum tersedia.",
  422: "Ada isian yang perlu diperbaiki.",
  429: "Terlalu banyak permintaan. Coba lagi beberapa saat lagi.",
  503: "Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti.",
};
export const PESAN_UMUM_BANTUAN = "Permintaan belum terkirim. Isian Anda masih ada; coba lagi.";
export const PESAN_TERHUBUNG_BANTUAN =
  "Gagal terhubung. Permintaan belum terkirim dan isian Anda masih ada. Periksa koneksi lalu coba lagi.";

/** Galat pengajuan dari respons API. Isi pesan server mentah tidak ditampilkan; pesan per isian dari server. */
export function galatAjukan(status: number, badan: unknown): GagalBantuan {
  const isian = status === 422 ? pesanPerIsian(bacaGalat(badan)) : {};
  return { ok: false, status, pesan: PESAN_AJUKAN[status] ?? PESAN_UMUM_BANTUAN, isian };
}

/** Pola token pembatalan dari kontrak `AccessRecoveryCancellationRequest` (openapi/public.json): base64url 43 karakter. */
const POLA_TOKEN = /^[A-Za-z0-9_-]{43}$/;

/**
 * Token dari fragmen tautan email (KEPUTUSAN-1006): HANYA bentuk persis `#t=<43 karakter base64url>`. Bentuk lain
 * (kunci lain atau tambahan, tanpa kunci, panjang 42/44, karakter di luar base64url, persen-enkode) = `null`, tanpa
 * memanggil API (review keamanan S-07: validasi skema ketat).
 */
export function bacaTokenFragmen(hash: string): string | null {
  const m = /^#t=([A-Za-z0-9_-]{43})$/.exec(hash);
  return m?.[1] ?? null;
}

/**
 * Pesan per status pembatalan (rancangan §3.2). 404 ditangani halaman sebagai "tidak berlaku". Pesan 429 memberi
 * jalur lain yang tidak bergantung pada IP (review keamanan S-04 butir 3, KEPUTUSAN-1008).
 */
export const PESAN_TIDAK_BERLAKU =
  "Tautan ini tidak berlaku lagi. Tautan mungkin sudah dipakai atau kedaluwarsa, atau permintaannya sudah selesai.";
const PESAN_BATAL: Record<number, string> = {
  404: PESAN_TIDAK_BERLAKU,
  429: "Terlalu banyak permintaan. Coba lagi beberapa saat lagi, atau masuk ke Member Area HR dan batalkan dari pemberitahuan di sana, atau hubungi Layanan Pelanggan.",
  503: "Layanan sedang tidak dapat memproses permintaan. Coba lagi nanti.",
};
export const PESAN_UMUM_BATAL = "Permintaan belum terkirim. Coba lagi.";
export const PESAN_TERHUBUNG_BATAL = "Gagal terhubung. Permintaan belum terkirim. Periksa koneksi lalu coba lagi.";

/** Galat pembatalan dari status. Isi respons tidak dipakai (404 seragam untuk semua sebab, KEPUTUSAN-936). */
export function galatBatal(status: number): GagalBantuan {
  return { ok: false, status, pesan: PESAN_BATAL[status] ?? PESAN_UMUM_BATAL, isian: {} };
}

export interface KlienBantuan {
  ajukan(isian: IsianBantuan): Promise<HasilBantuan<DiterimaBantuan>>;
  /** "Bukan saya, batalkan" dengan token dari fragmen tautan email; token hanya di badan POST. */
  batalkan(token: string): Promise<HasilBantuan<null>>;
}

export interface OpsiKlienBantuan {
  /** Bawaan: asal halaman yang sama (Caddy host korporat, snippet `korporat-pemulihan-publik.caddy`). */
  readonly basis?: string;
  readonly fetch?: typeof fetch;
  /** Batas klien (KU-02: 15 detik). */
  readonly batasMs?: number;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

function pesanDiterima(data: unknown): DiterimaBantuan {
  const isi = bacaData(data);
  const message = typeof isi === "object" && isi !== null && "message" in isi ? isi.message : null;
  return { message: typeof message === "string" ? message : null };
}

/**
 * Klien pemulihan akses HR publik dari browser (pola `lib/daftar/klien.ts`, KEPUTUSAN-372): langsung ke API publik
 * di asal web korporat yang sama, BUKAN lewat BFF. Tanpa cookie (`credentials: "omit"`), tanpa token CSRF, tanpa
 * sesi: endpoint publik tidak memakai otoritas ambien (ADR-012 amandemen KEPUTUSAN-323).
 */
export function buatKlienBantuan(opsi: OpsiKlienBantuan = {}): KlienBantuan {
  const fetchKustom = opsi.fetch;
  const batas = opsi.batasMs ?? 15_000;
  const c = createPublicClient({
    baseUrl: opsi.basis ?? (typeof window === "undefined" ? "" : window.location.origin),
    credentials: "omit",
    ...(fetchKustom === undefined ? {} : { fetch: (r: Request) => fetchKustom(r) }),
  });
  const kirim = async (p: () => Promise<Respons>): Promise<Respons | null> => {
    try {
      return await p();
    } catch {
      return null;
    }
  };
  return {
    ajukan: async (isian) => {
      const r = await kirim(() =>
        c.POST("/v1/public/corporate-access-recovery-requests", {
          body: badanBantuan(isian),
          signal: AbortSignal.timeout(batas),
        }),
      );
      if (r === null) return { ok: false, status: 0, pesan: PESAN_TERHUBUNG_BANTUAN, isian: {} };
      if (!r.response.ok) return galatAjukan(r.response.status, r.error);
      return { ok: true, data: pesanDiterima(r.data) };
    },
    batalkan: async (token) => {
      // Lapis kedua: token berformat salah tidak pernah dikirim (halaman sudah menyaringnya).
      if (!POLA_TOKEN.test(token)) return galatBatal(404);
      const r = await kirim(() =>
        c.POST("/v1/public/corporate-access-recovery-cancellations", {
          body: { token },
          signal: AbortSignal.timeout(batas),
        }),
      );
      if (r === null) return { ok: false, status: 0, pesan: PESAN_TERHUBUNG_BATAL, isian: {} };
      if (!r.response.ok) return galatBatal(r.response.status);
      return { ok: true, data: null };
    },
  };
}
