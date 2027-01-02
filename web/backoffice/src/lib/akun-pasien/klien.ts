import { createBackofficeClient, RC, bacaData, bacaGalat, bacaItems, pesanPerIsian } from "@rs/api-client";
import { BASIS_BFF, type Gagal as GagalDasar, type OpsiKlien } from "../verifikasi/klien.ts";
import type { AkunPasien } from "./model.ts";
import { PESAN_SESI_BERAKHIR } from "../sesi.ts";

/**
 * Galat klien akun pasien: bentuk dasar ditambah `isian` (pesan pertama per isian, hanya untuk 422) supaya galat isian
 * alasan dari server tampil di bawah isian alasan, bukan di Alert galat server (bo35).
 */
export interface Gagal extends GagalDasar {
  readonly isian?: Readonly<Record<string, string>>;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Isian 422 dari respons; status lain tanpa isian. */
const isianDari = (status: number, badan: unknown) => (status === 422 ? { isian: pesanPerIsian(bacaGalat(badan)) } : {});

const PESAN_STATUS: Record<number, string> = {
  401: PESAN_SESI_BERAKHIR,
  403: "Akun Anda bukan Super Admin atau Layanan Pelanggan, jadi tidak dapat mengelola akun pasien.",
  404: "Akun pasien tidak ditemukan.",
  422: "Isian tidak valid. Periksa isian lalu coba lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Pesan 409 `3005` per aksi (US-207 AC1, AC4). */
const PESAN_KONFLIK = {
  nonaktifkan:
    "Akun ini tidak dapat dinonaktifkan: sudah nonaktif, penonaktifan sebelumnya masih diproses, atau pendaftarannya belum selesai. Data dimuat ulang.",
  aktifkan:
    "Akun belum dapat diaktifkan kembali: penonaktifan sebelumnya masih diproses (coba lagi sesaat lagi) atau belum tuntas (nonaktifkan lagi dulu), akun sudah aktif, atau datanya sudah dianonimkan. Data dimuat ulang.",
} as const;

/** Galat dari respons API (ADR-034); teks dari kode dan status, isi respons tidak pernah dicatat ke console. */
export function galatAkunPasien(status: number, badan: unknown, aksi?: keyof typeof PESAN_KONFLIK): Gagal {
  const kode = bacaGalat(badan).kode;
  let pesan: string;
  if (kode === RC.csrfDitolak) {
    pesan = "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.";
  } else if (status === 409 && kode === RC.konflikStatus && aksi !== undefined) {
    pesan = PESAN_KONFLIK[aksi];
  } else {
    pesan = PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  }
  return { ok: false, status, kode, pesan, ...isianDari(status, badan) };
}

/** Pesan galat atur ulang verifikasi WhatsApp (US-207 AC5), per kode. */
export function galatAturUlang(status: number, badan: unknown): Gagal {
  const kode = bacaGalat(badan).kode;
  let pesan: string;
  if (kode === RC.csrfDitolak) {
    pesan = "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.";
  } else if (status === 403) {
    pesan = "Hanya Layanan Pelanggan yang dapat mengatur ulang verifikasi WhatsApp pasien.";
  } else if (kode === RC.emailAkunBaruBerganti) {
    pesan = "Email akun ini berganti kurang dari 72 jam lalu, jadi tautan belum dapat dikirim. Ikuti prosedur verifikasi identitas pasien.";
  } else if (status === 409 && kode === RC.konflikStatus) {
    pesan = "Atur ulang belum dapat dimulai: akun tidak aktif, atau atur ulang sebelumnya masih diproses. Data dimuat ulang.";
  } else if (status === 429) {
    pesan = "Sudah 3 kali dikirim untuk akun ini dalam 24 jam. Coba lagi besok atau eskalasikan ke supervisor.";
  } else {
    pesan = PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  }
  return { ok: false, status, kode, pesan, ...isianDari(status, badan) };
}

export interface HasilAturUlang {
  readonly account_id: string;
  readonly request_id: string;
  readonly expires_at: string;
}

export interface HasilStatus {
  readonly account_id: string;
  readonly status: string;
}

export interface KlienAkunPasien {
  /** Cari akun pasien dengan email lengkap (tanpa pencarian sebagian). */
  cari(email: string): Promise<Hasil<readonly AkunPasien[]>>;
  /** Menonaktifkan akun pasien dengan alasan (US-207 AC1). */
  nonaktifkan(id: string, alasan: string): Promise<Hasil<HasilStatus>>;
  /** Mengaktifkan kembali akun pasien nonaktif dengan alasan (US-207 AC4). */
  aktifkan(id: string, alasan: string): Promise<Hasil<HasilStatus>>;
  /** Mengirim tautan konfirmasi atur ulang verifikasi WhatsApp ke email akun (US-207 AC5, hanya Layanan Pelanggan). */
  aturUlangVerifikasi(id: string, alasan: string): Promise<Hasil<HasilAturUlang>>;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienAkunPasien(csrfToken: string, opsi: OpsiKlien = {}): KlienAkunPasien {
  const fetchBff = opsi.fetch;
  const c = createBackofficeClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (badan: unknown) => T, aksi?: keyof typeof PESAN_KONFLIK): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galatAkunPasien(503, null);
    }
    if (!r.response.ok) return galatAkunPasien(r.response.status, r.error, aksi);
    return { ok: true, data: ambil(r.data) };
  };
  return {
    cari: (email) =>
      kerjakan(c.POST("/backoffice/v1/patient-account-searches", { body: { email: email.trim() } }), (b) => bacaItems(b) as readonly AkunPasien[]),
    nonaktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/patient-accounts/{account_id}/deactivate", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        }),
        (b) => bacaData(b) as HasilStatus,
        "nonaktifkan",
      ),
    aktifkan: (id, alasan) =>
      kerjakan(
        c.POST("/backoffice/v1/patient-accounts/{account_id}/reactivate", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        }),
        (b) => bacaData(b) as HasilStatus,
        "aktifkan",
      ),
    aturUlangVerifikasi: async (id, alasan) => {
      let r: Respons;
      try {
        r = await c.POST("/backoffice/v1/patient-accounts/{account_id}/factor-resets", {
          params: { path: { account_id: id } },
          body: { reason: alasan.trim() },
        });
      } catch {
        return galatAturUlang(503, null);
      }
      if (!r.response.ok) return galatAturUlang(r.response.status, r.error);
      return { ok: true, data: bacaData(r.data) as HasilAturUlang };
    },
  };
}
