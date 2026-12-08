import { createBffCore, createBffRoutes, loadBffConfig, type BffCore } from "@rs/bff-auth";

/**
 * Nama aplikasi BFF; harus sama dengan `BFF_APP_NAME` (nama cookie sesi `__Host-rs_korporat_sid`, awalan kunci
 * Valkey). Satu-satunya BFF yang boleh memegang token realm `korporat` (ADR-027 butir 1, ADR-025).
 */
export const BFF_APP = "korporat";

let core: Promise<BffCore> | null = null;

/**
 * Dibuat saat permintaan pertama, bukan saat modul dimuat (`next build` mengimpor modul rute tanpa env).
 * Kegagalan tidak di-cache supaya Valkey/OpenBao yang pulih bisa dipakai tanpa restart.
 */
export const getCore = (): Promise<BffCore> =>
  (core ??= createBffCore(loadBffConfig(process.env)).catch((e: unknown) => {
    core = null;
    throw e;
  }));

/**
 * Namespace API Rust kanal korporat (ADR-027 butir 2, KEPUTUSAN-251): `/v1/corporate/...` (dipanggil browser
 * sebagai `/bff/v1/corporate/...`). Path lain, termasuk namespace backoffice, portal, dan pasien, dijawab 404
 * tanpa diteruskan: sesi korporat tidak dapat memanggil API kanal lain. Batas sesi (idle 30 menit, mutlak
 * 12 jam, ADR-011 butir 7 dan ADR-027 butir 3) adalah kebijakan bawaan `SessionManager`.
 * `loginErrorPath` harus halaman publik: halaman terautentikasi mengalihkan ke login lagi (putaran).
 * `keepSessionOnPendingActivation`: 401 `2007` tidak mengakhiri sesi (layar "Aktivasi akun belum selesai" tanpa
 * putaran login SSO, KEPUTUSAN-855/858); hanya BFF ini yang menyalakannya.
 * `keepSessionOnReauthRequired`: 401 `2008` (autentikasi ulang untuk jawaban rekan pemulihan akses) tidak mengakhiri
 * sesi; halaman membuka `/auth/login?reauth=1` (login ulang `max_age=0`, TD-247, KEPUTUSAN-1040/1041).
 * `maxBodyBytes` = PB-23 (2.097.152 byte, KEPUTUSAN-782): impor peserta CSV (CR-051 P5, US-1907) dikirim langsung
 * sebagai badan `text/csv` ke API (usulan adendum ADR-028 butir 6, tanpa URL presigned); API menegakkan batas yang sama.
 */
export const OPSI_ROUTES = {
  allowedApiPrefixes: ["v1/corporate/"],
  defaultReturnPath: "/",
  loginErrorPath: "/masuk-gagal",
  afterLogoutPath: "/",
  keepSessionOnPendingActivation: true,
  keepSessionOnReauthRequired: true,
  maxBodyBytes: 2_097_152,
} as const;

export const routes = createBffRoutes(getCore, OPSI_ROUTES);
