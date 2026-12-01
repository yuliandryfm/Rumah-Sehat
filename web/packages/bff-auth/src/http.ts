// Respons HTTP BFF: envelope ADR-034 dengan kode dari registry docs/05-response-codes.md (coding-standards
// §3.5: galat BFF sendiri memakai envelope dan kode dari registry yang sama), header keamanan, ID korelasi
// (coding-standards §4.2), dan cookie `__Host-` (SRC-408).

import { randomUUID } from "node:crypto";

/** Kode yang dipakai BFF. Test `codes.test.ts` memastikan setiap kode terdaftar dengan pesan sama. */
export const BFF_CODES = {
  ok: { rc: "0000", http: 200, message: "Berhasil" },
  badRequest: { rc: "1003", http: 400, message: "Permintaan tidak dapat dibaca" },
  unauthenticated: { rc: "2001", http: 401, message: "Belum login atau sesi berakhir" },
  forbidden: { rc: "2003", http: 403, message: "Tidak diizinkan" },
  csrfRejected: { rc: "2005", http: 403, message: "Permintaan tidak dapat diverifikasi" },
  notFound: { rc: "3001", http: 404, message: "Data tidak ditemukan" },
  tooLarge: { rc: "1005", http: 413, message: "Permintaan atau berkas terlalu besar" },
  unsupportedType: { rc: "1004", http: 415, message: "Jenis berkas tidak didukung" },
  validation: { rc: "1001", http: 422, message: "Data tidak valid" },
  statusConflict: { rc: "3005", http: 409, message: "Konflik status" },
  upstreamBadGateway: { rc: "4002", http: 502, message: "Layanan pihak ketiga tidak merespons dengan benar" },
  upstreamTimeout: { rc: "4001", http: 504, message: "Layanan pihak ketiga melewati batas waktu" },
  rateLimited: { rc: "1006", http: 429, message: "Terlalu banyak permintaan" },
  internal: { rc: "9001", http: 500, message: "Terjadi kesalahan pada sistem" },
  unavailable: { rc: "9003", http: 503, message: "Layanan sedang tidak tersedia" },
} as const;

/** Kode untuk galat upstream tanpa isi JSON, menurut status HTTP-nya. */
export const UPSTREAM_CODES: Readonly<Record<number, BffCode>> = {
  400: BFF_CODES.badRequest,
  401: BFF_CODES.unauthenticated,
  403: BFF_CODES.forbidden,
  404: BFF_CODES.notFound,
  409: BFF_CODES.statusConflict,
  413: BFF_CODES.tooLarge,
  415: BFF_CODES.unsupportedType,
  422: BFF_CODES.validation,
  429: BFF_CODES.rateLimited,
  500: BFF_CODES.internal,
  502: BFF_CODES.upstreamBadGateway,
  503: BFF_CODES.unavailable,
  504: BFF_CODES.upstreamTimeout,
};

export type BffCode = (typeof BFF_CODES)[keyof typeof BFF_CODES];

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** ID korelasi: nilai masuk hanya bila UUID sah; bila tidak, UUID baru. */
export function correlationIdOf(request: Request): string {
  const v = request.headers.get("x-correlation-id");
  return v !== null && UUID.test(v) ? v.toLowerCase() : randomUUID();
}

/** Header untuk semua respons BFF: tanpa cache (data sesi dan data bisnis tidak disimpan perantara). */
export function baseHeaders(correlationId: string): Headers {
  return new Headers({
    "Cache-Control": "no-store",
    Pragma: "no-cache",
    "X-Content-Type-Options": "nosniff",
    "Referrer-Policy": "no-referrer",
    "X-Correlation-Id": correlationId,
  });
}

/** Satu-satunya pembentuk isi respons BFF. ID korelasi hanya di header (ADR-034 butir 4). */
function envelope(code: BffCode, data: object, correlationId: string, setCookies: readonly string[]): Response {
  const headers = baseHeaders(correlationId);
  headers.set("Content-Type", "application/json");
  for (const c of setCookies) {
    headers.append("Set-Cookie", c);
  }
  return new Response(JSON.stringify({ metadata: { rc: code.rc, message: code.message }, data }), { status: code.http, headers });
}

export function problem(code: BffCode, correlationId: string, setCookies: readonly string[] = []): Response {
  return envelope(code, {}, correlationId, setCookies);
}

export function success(data: object, correlationId: string, setCookies: readonly string[] = []): Response {
  return envelope(BFF_CODES.ok, data, correlationId, setCookies);
}

/**
 * Galat upstream berformat ADR-034: JSON dengan `metadata.rc` empat digit. Isi JSON lain dianggap isi bawaan
 * proxy atau kerangka.
 */
export function isEnvelopeError(body: string): boolean {
  try {
    const v = JSON.parse(body) as { metadata?: { rc?: unknown } } | null;
    const rc = v?.metadata?.rc;
    return typeof rc === "string" && /^[0-9]{4}$/.test(rc);
  } catch {
    return false;
  }
}

/**
 * Isi pengganti untuk galat upstream tanpa envelope (isi bawaan proxy atau kerangka, ADR-034). Status upstream
 * dipertahankan dengan kode yang terdaftar untuk status itu; 405 menjadi 404 (KU-03). Status tanpa baris di
 * registry memakai kode galat umum.
 */
export function upstreamProblem(upstreamStatus: number, headers: Headers, correlationId: string): Response {
  const status = upstreamStatus === 405 ? 404 : upstreamStatus;
  const code = UPSTREAM_CODES[status] ?? (status < 500 && status >= 400 ? BFF_CODES.badRequest : BFF_CODES.internal);
  const r = problem(code, correlationId);
  const out = new Headers(headers);
  out.set("Content-Type", r.headers.get("Content-Type") ?? "application/json");
  for (const h of ["Content-Disposition", "Content-Language", "ETag", "Last-Modified"]) {
    out.delete(h);
  }
  return new Response(r.body, { status, headers: out });
}

export function redirect(location: string, correlationId: string, setCookies: readonly string[] = []): Response {
  const headers = baseHeaders(correlationId);
  headers.set("Location", location);
  for (const c of setCookies) {
    headers.append("Set-Cookie", c);
  }
  return new Response(null, { status: 303, headers });
}

// --- Cookie ---

export interface CookieNames {
  readonly session: string;
  readonly login: string;
}

/**
 * Nama cookie per aplikasi. Prefiks `__Host-` mewajibkan `Secure`, tanpa `Domain`, dan `Path=/`, sehingga
 * cookie hanya dikirim ke host yang menyetelnya [SRC-408]. Nama aplikasi ikut di nama cookie karena cookie
 * tidak dipisah per port (backoffice dan portal lokal di 127.0.0.1 dengan port berbeda).
 */
export function cookieNames(appName: string): CookieNames {
  return { session: `__Host-rs_${appName}_sid`, login: `__Host-rs_${appName}_login` };
}

/**
 * `HttpOnly` (tidak terbaca JavaScript), `Secure`, `SameSite=Lax`. Lax (bukan Strict) karena callback OIDC
 * tiba sebagai navigasi lintas situs dari Keycloak dan cookie transaksi login harus ikut; perlindungan CSRF
 * utama tetap token synchronizer + pemeriksaan Origin (WEB-04) [SRC-595].
 */
export function setCookie(name: string, value: string, maxAgeSeconds?: number): string {
  const base = `${name}=${value}; Path=/; Secure; HttpOnly; SameSite=Lax`;
  return maxAgeSeconds === undefined ? base : `${base}; Max-Age=${String(Math.floor(maxAgeSeconds))}`;
}

export function clearCookie(name: string): string {
  return `${name}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0`;
}

/** Nilai cookie dari header `Cookie`, atau `undefined`. Hanya nilai berbentuk ID acak yang dikembalikan. */
export function readCookie(request: Request, name: string): string | undefined {
  const header = request.headers.get("cookie");
  if (header === null) {
    return undefined;
  }
  for (const part of header.split(";")) {
    const i = part.indexOf("=");
    if (i > 0 && part.slice(0, i).trim() === name) {
      const v = part.slice(i + 1).trim();
      return /^[A-Za-z0-9_-]{43}$/.test(v) ? v : undefined;
    }
  }
  return undefined;
}

/** Path relatif aman untuk redirect setelah login (mencegah open redirect). */
export function safeReturnPath(value: string | null, fallback: string): string {
  // Review keamanan F1-T42 B-1: input ambigu ditolak SEBELUM parsing, lalu hasil normalisasi `URL` wajib
  // identik dengan input dan tidak diawali `//` atau `/\`.
  if (value === null || value.length === 0 || value.length > 512) {
    return fallback;
  }
  // Daftar izin karakter: tanpa backslash, spasi, tab/newline/karakter kontrol, `#`, atau non-ASCII.
  if (!/^\/[A-Za-z0-9\-._~!$&'()*+,;=:@/%?]*$/.test(value)) {
    return fallback;
  }
  // Encoding yang dapat dinormalkan menjadi titik, garis miring, backslash, atau karakter kontrol; `%` liar.
  if (/%(2e|2f|5c|[01][0-9a-f]|7f)/i.test(value) || /%(?![0-9a-f]{2})/i.test(value)) {
    return fallback;
  }
  const path = value.split("?", 1)[0] ?? "";
  if (path !== "/") {
    const segments = path.slice(1).split("/");
    // Segmen `.`/`..` dan segmen kosong (`//`, `/a//b`) ditolak; hanya garis miring akhir tunggal yang boleh.
    if (segments.some((seg, i) => seg === "." || seg === ".." || (seg === "" && i !== segments.length - 1))) {
      return fallback;
    }
  }
  let u: URL;
  try {
    u = new URL(value, "http://bff.invalid");
  } catch {
    return fallback;
  }
  const hasil = `${u.pathname}${u.search}`;
  if (u.origin !== "http://bff.invalid" || hasil !== value || hasil.startsWith("//") || hasil.startsWith("/\\")) {
    return fallback;
  }
  return hasil;
}
