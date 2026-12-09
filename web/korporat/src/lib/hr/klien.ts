import { createKorporatClient, RC, bacaData, bacaGalat, bacaItems, type KorporatComponents } from "@rs/api-client";

type S = KorporatComponents["schemas"];

export type AnggotaHr = S["HrMemberDto"];
export type StatusHr = S["HrStatusDto"];
export type HasilNonaktif = S["HrDeactivatedDto"];
export type HasilUndangan = S["HrInvitationAcceptedDto"];
/** Peran HR di perusahaan (CR-054 P2): `hr` atau `super_admin`. */
export type PeranHr = S["HrRoleDto"];
export type HasilUbahPeran = S["HrRoleChangedDto"];

export interface Gagal {
  readonly ok: false;
  readonly status: number;
  readonly kode: string | null;
  readonly pesan: string;
}
export type Hasil<T> = { readonly ok: true; readonly data: T } | Gagal;

/** Path di openapi/korporat.json sudah berawalan `/v1/corporate/`; dari browser dipanggil lewat `/bff`. */
export const BASIS_BFF = "/bff";

/** Kode 401 akun nonaktif (docs/05-response-codes.md, KU-10): hanya untuk pemegang sesi yang sah. */
export const KODE_AKUN_NONAKTIF = RC.akunNonaktif;
/** Kode 401 aktivasi akun belum selesai (KEPUTUSAN-855, TD-211): sesi BFF tetap ada, layar tanpa pengalihan. */
export const KODE_AKTIVASI_DIPROSES = RC.aktivasiDiproses;
/** Kode 409 penonaktifan HR (openapi/korporat.json; docs/05-response-codes.md). */
export const KODE_HR_DIRI_SENDIRI = RC.aksiAkunSendiri;
export const KODE_HR_AKTIF_TERAKHIR = RC.hrAktifTerakhir;
export const KODE_SUDAH_NONAKTIF = RC.konflikStatus;
/** Kode 409 Super Admin HR aktif terakhir tidak dapat diturunkan atau mundur (CR-054 P2). */
export const KODE_SUPER_ADMIN_TERAKHIR = RC.superAdminHrTerakhir;
/** Kode 403 kebijakan rute: pemanggil bukan Super Admin HR (atau perusahaan belum Aktif). */
export const KODE_TIDAK_DIIZINKAN = RC.tidakDiizinkan;
/** Kode 403 BFF untuk penolakan CSRF/Origin (`web/packages/bff-auth/src/http.ts`): bukan status perusahaan. */
export const KODE_CSRF_DITOLAK = RC.csrfDitolak;

/** Teks per kode respons (409, dan 403 CSRF dari BFF); dipilih dari kode, bukan dari isi respons mentah. */
const PESAN_KODE: Record<string, string> = {
  [KODE_HR_AKTIF_TERAKHIR]: "HR aktif terakhir tidak dapat dinonaktifkan.",
  [KODE_HR_DIRI_SENDIRI]: "Anda tidak dapat menonaktifkan akun Anda sendiri.",
  [KODE_SUDAH_NONAKTIF]: "Akun HR ini sudah nonaktif.",
  [KODE_SUPER_ADMIN_TERAKHIR]:
    "Perusahaan harus tetap punya minimal satu Super Admin HR aktif. Jadikan HR lain Super Admin terlebih dahulu.",
  [KODE_CSRF_DITOLAK]: "Permintaan tidak dapat diverifikasi. Muat ulang halaman lalu coba lagi.",
};

const PESAN_STATUS: Record<number, string> = {
  401: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan.",
  403: "Perusahaan Anda belum aktif, sehingga menu ini belum dapat dipakai.",
  404: "Data tidak ditemukan.",
  422: "Email tidak valid. Periksa penulisan email lalu coba lagi.",
  429: "Terlalu banyak permintaan. Coba lagi sebentar lagi.",
  503: "Layanan sedang tidak tersedia. Coba lagi nanti.",
};

/** Galat dari respons API (ADR-034). Isi galat mentah tidak pernah ditampilkan atau dicatat. */
export function galat(status: number, badan: unknown): Gagal {
  const g = bacaGalat(badan);
  const kode = g.kode;
  const pesan = (kode === null ? undefined : PESAN_KODE[kode]) ?? PESAN_STATUS[status] ?? "Permintaan gagal. Coba lagi.";
  return { ok: false, status, kode, pesan };
}

export interface KlienHr {
  daftar(): Promise<Hasil<readonly AnggotaHr[]>>;
  nonaktifkan(id: string): Promise<Hasil<HasilNonaktif>>;
  /** Jawaban 202 selalu `{status: processing}`, juga untuk email yang sudah terdaftar (anti-enumerasi, KEPUTUSAN-306). */
  undang(email: string, jadikanSuperAdmin?: boolean): Promise<Hasil<HasilUndangan>>;
  /** Ubah peran HR lain, atau mundur dari Super Admin bila `id` keanggotaan sendiri (CR-054 P2). */
  ubahPeran(id: string, peran: PeranHr): Promise<Hasil<HasilUbahPeran>>;
}

export interface OpsiKlien {
  readonly basis?: string;
  readonly fetch?: typeof fetch;
}

interface Respons {
  readonly data?: unknown;
  readonly error?: unknown;
  readonly response: Response;
}

/** Klien dari browser lewat BFF; token CSRF sesi di `X-CSRF-Token` (token OIDC tidak ada di browser). */
export function buatKlienHr(csrfToken: string, opsi: OpsiKlien = {}): KlienHr {
  const fetchBff = opsi.fetch;
  const c = createKorporatClient({
    baseUrl: opsi.basis ?? BASIS_BFF,
    headers: { "x-csrf-token": csrfToken },
    ...(fetchBff === undefined ? {} : { fetch: (r: Request) => fetchBff(r) }),
  });
  const kerjakan = async <T>(p: Promise<Respons>, ambil: (data: unknown, r: Respons) => T): Promise<Hasil<T>> => {
    let r: Respons;
    try {
      r = await p;
    } catch {
      return galat(503, null);
    }
    if (!r.response.ok) return galat(r.response.status, r.error);
    return { ok: true, data: ambil(bacaData(r.data), r) };
  };
  return {
    daftar: () => kerjakan(c.GET("/v1/corporate/members"), (_d, r) => bacaItems(r.data) as readonly AnggotaHr[]),
    nonaktifkan: (id) =>
      kerjakan(
        c.POST("/v1/corporate/members/{corporate_member_id}/deactivate", { params: { path: { corporate_member_id: id } } }),
        (d) => d as HasilNonaktif,
      ),
    undang: (email, jadikanSuperAdmin = false) =>
      kerjakan(
        c.POST("/v1/corporate/member-invitations", { body: { email, make_super_admin: jadikanSuperAdmin } }),
        (d) => d as HasilUndangan,
      ),
    ubahPeran: (id, peran) =>
      kerjakan(
        c.PUT("/v1/corporate/members/{corporate_member_id}/role", {
          params: { path: { corporate_member_id: id } },
          body: { role: peran },
        }),
        (d) => d as HasilUbahPeran,
      ),
  };
}
