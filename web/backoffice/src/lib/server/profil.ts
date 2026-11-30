import { freshTokens, type Session } from "@rs/bff-auth";
import type { ProfilAdmin } from "../../komponen/KerangkaBackoffice.tsx";
import { profilDariRespons } from "../profil.ts";
import { getCore } from "./bff.ts";
import { korelasiPermintaan } from "./korelasi.ts";

/** Path profil sesi admin di API Rust (`openapi/backoffice.json`, operation `admin_profile_get`). */
export const PATH_PROFIL = "backoffice/v1/me";

/** Batas waktu panggilan profil: tata letak tidak boleh tertahan lama hanya demi menu (gagal → menu "semua"). */
export const BATAS_WAKTU_PROFIL_MS = 5_000;

export interface DepsProfil {
  /** Token akses sesi yang masih berlaku, atau `null` bila sesi dicabut/tidak dapat disegarkan. */
  readonly token: () => Promise<string | null>;
  /** `BFF_API_BASE_URL` (alamat internal API Rust). */
  readonly apiBase: URL;
  /** ID korelasi permintaan halaman (diteruskan ke API Rust untuk penelusuran log). */
  readonly correlationId: string;
  readonly fetch?: typeof fetch;
  readonly timeoutMs?: number;
}

/**
 * Mengambil profil admin (email dan sub-peran) dari API Rust dengan token sesi di sisi server (ADR-024 butir 3:
 * token tidak pernah ke browser). Gagal-tertutup (KEPUTUSAN-621): token tidak ada, galat jaringan, batas waktu,
 * status selain 200, atau badan tidak sesuai kontrak → `null` (hanya menu untuk semua admin). Tidak mengakhiri
 * sesi saat 401: pengakhiran sesi tetap tugas proxy BFF pada permintaan data berikutnya. Isi respons dan galat
 * tidak dicatat (memuat email).
 */
export async function ambilProfilAdmin(deps: DepsProfil): Promise<ProfilAdmin | null> {
  try {
    const token = await deps.token();
    if (token === null) return null;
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
      signal: AbortSignal.timeout(deps.timeoutMs ?? BATAS_WAKTU_PROFIL_MS),
    });
    if (r.status !== 200) {
      await r.body?.cancel();
      return null;
    }
    return profilDariRespons(r.status, await r.json());
  } catch {
    return null;
  }
}

/** Profil admin untuk sesi BFF `sesi` (dipakai tata letak terautentikasi). */
export async function profilSesi(sesi: Session): Promise<ProfilAdmin | null> {
  // Di luar try: API dinamis Next.js (`headers()`) memberi sinyal lewat exception yang tidak boleh ditelan.
  const correlationId = await korelasiPermintaan();
  let core: Awaited<ReturnType<typeof getCore>>;
  try {
    core = await getCore();
  } catch {
    return null;
  }
  return ambilProfilAdmin({
    apiBase: core.config.apiBaseUrl,
    correlationId,
    token: async () => {
      const t = await freshTokens(core, sesi);
      return t.kind === "ok" ? t.tokens.access_token : null;
    },
  });
}
