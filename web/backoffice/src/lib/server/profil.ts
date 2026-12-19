import { freshTokens, jsonLogger, type BffLogger, type Session } from "@rs/bff-auth";
import { redirect } from "next/navigation";
import { cache } from "react";
import type { ProfilAdmin } from "../../komponen/KerangkaBackoffice.tsx";
import { profilDariRespons } from "../profil.ts";
import { getCore } from "./bff.ts";
import { korelasiPermintaan } from "./korelasi.ts";
import { sesiPermintaan } from "./sesi.ts";

/** Path profil sesi admin di API Rust (`openapi/backoffice.json`, operation `admin_profile_get`). */
export const PATH_PROFIL = "backoffice/v1/me";

/**
 * Tenggat tunggal seluruh pengambilan profil, termasuk penyegaran token (`freshTokens`) dan panggilan API
 * (KEPUTUSAN-621): tata letak tidak boleh tertahan lama hanya demi menu (lewat tenggat → menu "semua").
 */
export const BATAS_WAKTU_PROFIL_MS = 5_000;

/**
 * Halaman publik tujuan saat API Rust menolak sesi (401). Di luar grup terautentikasi dan tidak memulai login
 * otomatis, sehingga tidak ada putaran pengalihan walau sesi SSO Keycloak masih aktif.
 */
export const PATH_SESI_BERAKHIR = "/sesi-berakhir";

/** Hasil pengambilan profil. */
export type HasilProfil =
  | { readonly jenis: "ada"; readonly profil: ProfilAdmin }
  /** API Rust menjawab 401 (sesi dicabut, akun nonaktif) atau token sesi tidak dapat disegarkan lagi. */
  | { readonly jenis: "ditolak"; readonly alasan: "upstream_401" | "refresh_rejected" }
  /** Galat lain (jaringan, tenggat, 403, 5xx, badan tidak sesuai kontrak): gagal-tertutup ke menu "semua". */
  | { readonly jenis: "gagal" };

const GAGAL: HasilProfil = { jenis: "gagal" };

export interface DepsProfil {
  /**
   * Token akses sesi yang masih berlaku; `null` bila sesi dicabut/token penyegar ditolak. Galat (Valkey atau
   * Keycloak tidak tersedia) dilempar dan dianggap `gagal`.
   */
  readonly token: () => Promise<string | null>;
  /** `BFF_API_BASE_URL` (alamat internal API Rust). */
  readonly apiBase: URL;
  /** ID korelasi permintaan halaman (diteruskan ke API Rust untuk penelusuran log). */
  readonly correlationId: string;
  readonly fetch?: typeof fetch;
  readonly timeoutMs?: number;
}

async function kerjakan(deps: DepsProfil, signal: AbortSignal): Promise<HasilProfil> {
  try {
    const token = await deps.token();
    if (token === null) return { jenis: "ditolak", alasan: "refresh_rejected" };
    if (signal.aborted) return GAGAL;
    const base = deps.apiBase;
    const target = new URL(`${base.pathname.replace(/\/+$/, "")}/${PATH_PROFIL}`, base);
    const r = await (deps.fetch ?? fetch)(target, {
      method: "GET",
      headers: {
        Accept: "application/json",
        Authorization: `Bearer ${token}`,
        "X-Correlation-Id": deps.correlationId,
      },
      redirect: "manual",
      cache: "no-store",
      signal,
    });
    if (r.status !== 200) {
      await r.body?.cancel();
      return r.status === 401 ? { jenis: "ditolak", alasan: "upstream_401" } : GAGAL;
    }
    const profil = profilDariRespons(r.status, await r.json());
    return profil === null ? GAGAL : { jenis: "ada", profil };
  } catch {
    return GAGAL;
  }
}

/**
 * Mengambil profil admin (email dan sub-peran) dari API Rust dengan token sesi di sisi server (ADR-024 butir 3:
 * token tidak pernah ke browser). Satu tenggat untuk seluruh langkah (KEPUTUSAN-621): lewat tenggat, panggilan
 * dibatalkan dan hasilnya `gagal`. Isi respons dan galat tidak dicatat (memuat email).
 */
export async function ambilProfilAdmin(deps: DepsProfil): Promise<HasilProfil> {
  const pengendali = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const tenggat = new Promise<HasilProfil>((selesai) => {
    timer = setTimeout(() => {
      pengendali.abort();
      selesai(GAGAL);
    }, deps.timeoutMs ?? BATAS_WAKTU_PROFIL_MS);
  });
  try {
    return await Promise.race([kerjakan(deps, pengendali.signal), tenggat]);
  } finally {
    clearTimeout(timer);
  }
}

export interface AksiSesi {
  /** Menghapus sesi BFF (`SessionManager.destroy`). */
  readonly hancurkan: (id: string) => Promise<void>;
  readonly logger: BffLogger;
  /** Pengalihan Next.js (`redirect`, melempar). */
  readonly alihkan: (path: string) => never;
  readonly correlationId: string;
}

/**
 * Menerapkan hasil profil pada sesi (KEPUTUSAN-621, review keamanan N-1): `ditolak` mengakhiri sesi BFF seperti
 * proxy BFF (`bff_session_revoked`), lalu mengalihkan ke {@link PATH_SESI_BERAKHIR}; `gagal` → `null` (menu "semua").
 * Kegagalan menghapus sesi dicatat dan pengalihan tetap dilakukan (pengguna tetap dikeluarkan dari halaman).
 */
export async function terapkanProfil(hasil: HasilProfil, sesiId: string, aksi: AksiSesi): Promise<ProfilAdmin | null> {
  if (hasil.jenis === "ada") return hasil.profil;
  if (hasil.jenis === "gagal") return null;
  try {
    await aksi.hancurkan(sesiId);
  } catch {
    aksi.logger.error("bff_session_destroy_failed", { correlation_id: aksi.correlationId });
  }
  aksi.logger.security("bff_session_revoked", { reason: hasil.alasan, correlation_id: aksi.correlationId });
  return aksi.alihkan(PATH_SESI_BERAKHIR);
}

/**
 * Profil admin untuk sesi BFF, sekali per permintaan halaman (React `cache`): tata letak dan halaman yang memerlukan
 * aplikasi Back Office (CR-063, "Pilih aplikasi") memakai satu panggilan `GET /backoffice/v1/me`.
 */
export const profilSesiPermintaan = cache(async (): Promise<ProfilAdmin | null> => profilSesi((await sesiPermintaan()).sesi));

/** Profil admin untuk sesi BFF `sesi` (dipakai tata letak terautentikasi). */
export async function profilSesi(sesi: Session): Promise<ProfilAdmin | null> {
  // Di luar try: API dinamis Next.js (`headers()`, `redirect()`) memberi sinyal lewat exception yang tidak boleh ditelan.
  const correlationId = await korelasiPermintaan();
  let core: Awaited<ReturnType<typeof getCore>>;
  try {
    core = await getCore();
  } catch {
    return null;
  }
  const hasil = await ambilProfilAdmin({
    apiBase: core.config.apiBaseUrl,
    correlationId,
    token: async () => {
      const t = await freshTokens(core, sesi);
      if (t.kind === "ok") return t.tokens.access_token;
      if (t.kind === "revoked") return null;
      throw new Error("token_unavailable");
    },
  });
  return terapkanProfil(hasil, sesi.id, {
    hancurkan: (id) => core.sessions.destroy(id),
    logger: jsonLogger(core.config.appName),
    alihkan: redirect,
    correlationId,
  });
}
