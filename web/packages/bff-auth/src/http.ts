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
 * Status HTTP dan pesan setiap kode galat di registry docs/05-response-codes.md (`codes.test.ts` membandingkan dua
 * arah). Galat upstream hanya diteruskan bila kodenya terdaftar untuk status itu, dan pesannya selalu dari tabel ini.
 */
export const ERROR_CODES: Readonly<Record<string, { readonly http: number; readonly message: string }>> = {
  "1001": { http: 422, message: "Data tidak valid" },
  "1003": { http: 400, message: "Permintaan tidak dapat dibaca" },
  "1004": { http: 415, message: "Jenis berkas tidak didukung" },
  "1005": { http: 413, message: "Permintaan atau berkas terlalu besar" },
  "1006": { http: 429, message: "Terlalu banyak permintaan" },
  "2001": { http: 401, message: "Belum login atau sesi berakhir" },
  "2003": { http: 403, message: "Tidak diizinkan" },
  "2004": { http: 401, message: "Akun nonaktif" },
  "2007": { http: 401, message: "Aktivasi akun belum selesai" },
  "2008": { http: 401, message: "Autentikasi ulang diperlukan" },
  "2009": { http: 401, message: "Notifikasi tidak dapat diverifikasi" },
  "2005": { http: 403, message: "Permintaan tidak dapat diverifikasi" },
  "2006": { http: 403, message: "Akun ini belum diizinkan mengelola master jenis layanan" },
  "3001": { http: 404, message: "Data tidak ditemukan" },
  "3005": { http: 409, message: "Konflik status" },
  "3006": { http: 409, message: "Kunci idempotensi sudah dipakai dengan isi berbeda" },
  "3101": { http: 409, message: "Aksi atas akun sendiri tidak diizinkan" },
  "3102": { http: 409, message: "Super Admin aktif terakhir tidak dapat dicabut" },
  "3103": { http: 409, message: "Auditor aktif terakhir tidak dapat dicabut" },
  "3104": { http: 409, message: "Versi teks persetujuan sudah berganti" },
  "3105": { http: 409, message: "HR aktif terakhir perusahaan tidak dapat dinonaktifkan" },
  "3106": { http: 409, message: "Teks persetujuan telah berubah. Muat ulang teks persetujuan lalu setujui kembali" },
  "3110": { http: 409, message: "NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan" },
  "3111": { http: 409, message: "Email HR sudah dipakai akun lain di realm korporat" },
  "3112": { http: 409, message: "Dokumen perusahaan hanya dapat dikelola saat perusahaan menunggu verifikasi atau ditolak" },
  "3113": { http: 409, message: "Dokumen perusahaan belum lengkap. NIB, NPWP, dan bukti kewenangan wajib ada sebelum disetujui" },
  "3114": { http: 409, message: "Pengajuan perusahaan berubah sejak Anda membukanya. Muat ulang detail lalu putuskan kembali" },
  "3115": { http: 409, message: "Lengkapi dokumen NIB, NPWP, dan bukti kewenangan sebelum mengajukan ulang" },
  "3116": { http: 409, message: "NIB sudah dipakai perusahaan Aktif lain. Pengajuan ini tidak dapat disetujui" },
  "3117": { http: 409, message: "Permintaan ini tidak dapat Anda proses (pemisahan tugas)" },
  "3118": { http: 409, message: "Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator" },
  "3119": { http: 409, message: "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan" },
  "3120": { http: 409, message: "Konfirmasi rekan HR masih ditunggu" },
  "3121": { http: 409, message: "Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak" },
  "3122": { http: 409, message: "Pesanan belum dapat dibuat karena pengaturan pajak belum lengkap. Hubungi kami" },
  "3123": { http: 409, message: "Harga atau ketersediaan paket berubah. Tinjau ringkasan terbaru lalu konfirmasi ulang" },
  "3124": { http: 409, message: "Penagihan korporat belum aktif sehingga mutasi bank belum dapat dicatat. Hubungi kami" },
  "3125": { http: 409, message: "Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku" },
  "3126": { http: 409, message: "Data peserta sama dengan peserta lain di perusahaan Anda" },
  "3127": { http: 409, message: "Data peserta sudah diubah. Muat ulang lalu ulangi" },
  "3128": { http: 409, message: "Nama grup sudah dipakai grup lain di perusahaan Anda" },
  "3129": { http: 409, message: "Grup sudah diubah. Muat ulang lalu ulangi" },
  "3130": { http: 409, message: "Tautan ubah email tidak berlaku. Ajukan ulang perubahan email" },
  "3131": { http: 409, message: "Daftar peserta berubah sejak pratinjau. Tinjau daftar peserta terbaru lalu lanjutkan" },
  "3132": { http: 409, message: "Data peserta berubah sejak pratinjau impor. Tinjau pratinjau terbaru lalu konfirmasi lagi" },
  "3133": { http: 409, message: "Pesanan sudah menerima pembayaran sehingga tidak dapat dibatalkan. Hubungi Layanan Pelanggan" },
  "3134": { http: 409, message: "Super Admin HR aktif terakhir perusahaan tidak dapat diturunkan atau dinonaktifkan" },
  "3135": { http: 409, message: "Masih ada pengajuan perubahan data perusahaan yang menunggu pemeriksaan" },
  "3136": { http: 409, message: "Undangan tidak berlaku. Minta HR perusahaan Anda mengirim ulang undangan" },
  "3137": {
    http: 409,
    message: "Undangan ini dikirim ke email lain. Minta HR perusahaan Anda mengirim ulang undangan ke email akun Anda",
  },
  "3138": { http: 429, message: "Batas kirim ulang undangan tercapai. Coba lagi besok" },
  "3139": { http: 409, message: "Undangan peserta ini tidak dapat dikirim ulang saat ini" },
  "3140": { http: 409, message: "Mutasi dengan rekening tujuan, tanggal valuta, dan referensi ini sudah tercatat" },
  "3141": { http: 409, message: "Total alokasi melebihi sisa mutasi yang belum dialokasikan" },
  "3142": { http: 409, message: "Nominal alokasi melebihi sisa tagihan invoice. Kelebihan tetap di mutasi" },
  "3143": { http: 409, message: "Invoice ini tidak dapat menerima pembayaran karena sudah Lunas atau Dibatalkan" },
  "3144": { http: 409, message: "Alokasi tidak dapat dibalik karena pesanan sudah terjadwal atau dilayani" },
  "3145": { http: 409, message: "Masih ada alokasi pembayaran yang belum dibalik" },
  "3146": { http: 409, message: "Pengirim tampak dari perusahaan lain. Centang konfirmasi lintas perusahaan lalu ulangi" },
  "3147": { http: 409, message: "Catatan ini tidak dapat Anda putuskan karena Anda yang mengajukannya. Minta Keuangan lain memutuskan" },
  "3148": { http: 409, message: "Tautan atur ulang verifikasi tidak berlaku. Hubungi Layanan Pelanggan Ruang Sehat" },
  "3149": {
    http: 409,
    message: "Email akun ini berganti kurang dari 72 jam lalu. Atur ulang lewat email belum dapat dimulai",
  },
  "3150": { http: 409, message: "Metode pembayaran ini tidak tersedia untuk invoice ini. Pilih metode lain" },
  "3151": { http: 409, message: "Pembayaran belum dapat dibuat. Coba lagi nanti atau hubungi Layanan Pelanggan" },
  "3152": {
    http: 409,
    message: "Masih ada instruksi pembayaran aktif untuk invoice ini. Lanjutkan instruksi tersebut atau tunggu sampai berakhir",
  },
  "3153": { http: 409, message: "Invoice ini tidak dapat dibayar" },
  "3154": { http: 409, message: "Rekening ini tidak dapat Anda putuskan karena Anda yang memasukkannya. Minta Verifikator lain memutuskan" },
  "3155": { http: 409, message: "Biaya metode pembayaran berubah. Periksa rincian terbaru lalu bayar lagi" },
  "3156": { http: 409, message: "Pesanan ini tidak dapat ditutup manual pada statusnya saat ini" },
  "3157": { http: 409, message: "Pesanan ini sudah punya pengajuan penutupan yang menunggu persetujuan" },
  "3158": { http: 409, message: "ID settlement ini sudah dipakai rekanan lain. Periksa kembali ID dari dashboard DOKU" },
  "3160": { http: 409, message: "Klinik tidak ditemukan atau tidak aktif. Pilih klinik dari daftar" },
  "3161": { http: 409, message: "Dokumen izin ini sudah disetujui dan tidak dapat diganti" },
  "3170": { http: 409, message: "Catat konfirmasi afiliasi dari klinik sebelum menyetujui" },
  "3171": { http: 409, message: "STR atau SIP sudah berakhir. Pengajuan tidak dapat disetujui" },
  "3172": { http: 409, message: "Berkas STR dan SIP belum lengkap. Pengajuan tidak dapat disetujui" },
  "3173": { http: 409, message: "Pengajuan tenaga kesehatan ini sudah diputuskan" },
  "3174": { http: 409, message: "Dokumen pengajuan berubah sejak Anda membukanya. Muat ulang lalu periksa kembali" },
  "3175": { http: 409, message: "Pesanan belum lunas. Jadwal hanya dapat ditetapkan setelah invoice lunas" },
  "3201": { http: 409, message: "Foto KTP tidak dapat diganti sampai pengajuan diputuskan atau dibatalkan" },
  "3202": { http: 409, message: "NIK ini tidak dapat dipakai untuk akun Anda. Hubungi Layanan Pelanggan bila ini NIK Anda." },
  "3203": { http: 409, message: "NIK sudah disetujui sebagai pemilik akun lain. Tolak pengajuan dengan alasan nik_unavailable." },
  "3204": { http: 409, message: "Pengajuan sudah diputuskan" },
  "3205": { http: 409, message: "Pengajuan ini tidak dapat Anda putuskan (pemisahan tugas). Pengajuan diputuskan Verifikator lain." },
  "3206": { http: 409, message: "Konfirmasi data diri Anda terlebih dahulu sebelum melanjutkan" },
  "3207": { http: 409, message: "Identitas penerima layanan belum disetujui" },
  "3208": { http: 409, message: "Jadwal yang dipilih sudah tidak tersedia. Pilih jadwal lain" },
  "3209": { http: 409, message: "Harga layanan berubah. Muat ulang harga terbaru sebelum memesan" },
  "3210": { http: 409, message: "Pesanan ini tidak dapat dibayar lagi" },
  "3211": { http: 409, message: "Metode pembayaran ini tidak tersedia. Pilih metode lain" },
  "3212": { http: 409, message: "Total pembayaran berubah. Periksa total terbaru lalu setujui untuk membayar" },
  "3213": { http: 409, message: "Layanan ini belum dapat dipesan atau dibayar saat ini. Coba lagi nanti atau hubungi Layanan Pelanggan" },
  "3214": { http: 409, message: "Bukti pembayaran tersedia setelah pesanan dibayar" },
  "3216": { http: 409, message: "NIK ini sudah tercatat untuk Anda atau anggota keluarga lain di akun ini" },
  "3217": { http: 409, message: "Tanggal lahir baru mengubah dokumen verifikasi (KTP atau Kartu Keluarga). Hapus lalu tambahkan kembali anggota keluarga ini" },
  "3218": { http: 409, message: "Jumlah anggota keluarga sudah mencapai batas. Hapus anggota keluarga yang tidak dipakai lebih dulu" },
  "3219": { http: 409, message: "Anggota keluarga ini masih punya pesanan terjadwal yang sudah dibayar. Hapus setelah pesanan selesai atau dibatalkan" },
  "3220": { http: 409, message: "Setujui persetujuan pemrosesan data versi terbaru sebelum memesan layanan" },
  "3221": { http: 409, message: "Persetujuan pemrosesan data Anda sudah ditarik. Berikan persetujuan kembali untuk memesan layanan" },
  "3222": { http: 409, message: "Pemrosesan data Anda sedang dibatasi sehingga layanan belum dapat dipesan" },
  "3223": { http: 409, message: "Check-in hanya dapat dicatat pada tanggal jadwal pendaftaran" },
  "3224": { http: 409, message: "Status pendaftaran tidak mengizinkan perubahan ini" },
  "3225": { http: 409, message: "Pendaftaran ini belum atau tidak lagi menerima hasil lab" },
  "3226": { http: 409, message: "Selesaikan pembayaran atau batalkan pesanan konsultasi yang masih menunggu sebelum memesan lagi" },
  "3227": { http: 409, message: "Pembayaran pesanan ini masih berjalan. Selesaikan pembayaran atau tunggu sampai batas waktunya berakhir sebelum membatalkan" },
  "3228": { http: 409, message: "Persetujuan pemrosesan data Anda sudah ditarik. Berikan persetujuan kembali untuk mengubah data" },
  "3229": { http: 409, message: "Pemrosesan data Anda sedang dibatasi sehingga data belum dapat diubah" },
  "3230": { http: 409, message: "Nominal pengembalian dana berubah. Periksa nominal terbaru lalu konfirmasi pembatalan" },
  "3231": { http: 409, message: "Jadwal layanan sudah dimulai sehingga pesanan tidak dapat dibatalkan" },
  "3232": { http: 409, message: "Refund ini sudah dikirim ke payment gateway sehingga tidak dapat dicatat sebagai transfer manual. Tunggu status dari payment gateway" },
  "3233": { http: 409, message: "Kewajiban ini sudah Selesai. Ajukan pembalikan untuk disetujui Super Admin" },
  "3234": { http: 409, message: "Pengajuan pembalikan kewajiban ini masih menunggu keputusan Super Admin" },
  "3235": { http: 409, message: "Pengajuan ini tidak dapat Anda putuskan karena Anda yang mengajukannya. Minta Super Admin lain memutuskan" },
  "3236": { http: 409, message: "Kewajiban pengganti hanya dapat diterbitkan sekali, untuk kewajiban yang sudah dibalik" },
  "3237": { http: 409, message: "Klaim tidak dapat diajukan untuk pesanan ini. Klaim hanya tersedia untuk layanan yang sudah dibayar, sampai batas pengajuan setelah jadwal berakhir" },
  "3238": { http: 409, message: "Pesanan ini sudah punya klaim. Satu pesanan hanya dapat diklaim satu kali" },
  "3239": { http: 409, message: "Ruang sesi belum dibuka. Silakan kembali saat jadwal sesi dimulai" },
  "3240": { http: 409, message: "Waktu sesi sudah berakhir" },
  "3241": { http: 409, message: "Pesanan ini sudah punya refund lain sehingga klaim tidak dapat disetujui. Tolak klaim dengan keterangan yang sesuai" },
  "3242": { http: 409, message: "Klaim ini tidak dapat Anda putuskan. Sebelum batas keputusan klaim diputuskan Layanan Pelanggan; sesudahnya hanya Super Admin" },
  "3260": { http: 409, message: "Invoice ini sudah punya nomor faktur pajak yang berlaku. Batalkan nomor itu dulu sebelum mencatat nomor baru" },
  "3290": { http: 409, message: "Kehadiran peserta tersedia setelah pesanan terjadwal" },
  "3291": { http: 409, message: "Kehadiran baru dapat dicatat mulai hari pelaksanaan" },
  "3292": { http: 409, message: "Ringkasan hasil tersedia setelah pesanan terjadwal" },
  "3293": { http: 409, message: "Ringkasan hasil baru dapat dicatat mulai hari pelaksanaan" },
  "3501": { http: 409, message: "Kode jenis layanan sudah dipakai" },
  "3502": { http: 409, message: "Harga rekanan untuk layanan ini baru saja berubah. Muat ulang lalu ulangi" },
  "3503": { http: 409, message: "Jenis layanan masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu" },
  "3504": { http: 409, message: "Data rekanan sudah diubah sejak Anda membukanya. Muat ulang lalu ulangi" },
  "3701": { http: 409, message: "Tiket sudah selesai lebih dari 7 hari dan tidak dapat dibuka kembali. Ajukan tiket baru" },
  "3702": { http: 403, message: "Penerusan tiket ke rekanan belum diaktifkan" },
  "4001": { http: 504, message: "Layanan pihak ketiga melewati batas waktu" },
  "4002": { http: 502, message: "Layanan pihak ketiga tidak merespons dengan benar" },
  "9001": { http: 500, message: "Terjadi kesalahan pada sistem" },
  "9003": { http: 503, message: "Layanan sedang tidak tersedia" },
};

/** Batas `errors[]` galat upstream yang diteruskan; di luar batas isi diganti isi bawaan BFF. */
export const UPSTREAM_ERRORS_LIMITS = {
  count: 200,
  field: /^[A-Za-z0-9_$.[\]-]{1,100}$/,
  code: /^[a-z0-9_]{1,64}$/,
  messageLength: 500,
} as const;

// Karakter kontrol C0, DEL, C1, dan pemisah baris/paragraf Unicode tidak pernah diteruskan di pesan isian.
// Semua karakter itu satu unit UTF-16, jadi pemeriksaan per unit cukup.
function hasUnsafeChar(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || (c >= 0x7f && c <= 0x9f) || c === 0x2028 || c === 0x2029) return true;
  }
  return false;
}

/**
 * 401 API yang **tidak** mengakhiri sesi BFF (KEPUTUSAN-855, TD-211): aktivasi akun HR belum tercatat. Token sah dan
 * API tetap menolak setiap permintaan sampai akun aktif (gagal-tertutup); sesi dipertahankan supaya "Coba lagi" di layar
 * web berhasil tanpa login ulang, dan tidak ada putaran login SSO otomatis.
 */
export const RC_KEEPS_SESSION_ON_401 = "2007";

/**
 * 401 API "autentikasi ulang diperlukan" (TD-247, KEPUTUSAN-1040; `docs/05-response-codes.md` 2008): token sah tetapi
 * `auth_time` terlalu lama untuk aksi berisiko (jawaban rekan pemulihan akses, ADR-032 butir 7.3 J1). Sesi BFF
 * dipertahankan hanya bila opsi `keepSessionOnReauthRequired` menyala dan isi 401 adalah envelope sah berkode ini;
 * browser lalu membuka `/auth/login?reauth=1` (login ulang `max_age=0`).
 */
export const RC_REAUTH_REQUIRED = "2008";

/** `true` bila isi galat yang sudah dibangun ulang ([`rebuildEnvelopeError`]) berkode `rc`. */
export function rebuiltErrorHasCode(rebuilt: string | null, rc: string): boolean {
  if (rebuilt === null) return false;
  const m = (JSON.parse(rebuilt) as { metadata?: { rc?: unknown } }).metadata;
  return m?.rc === rc;
}

/** Batas baca isi galat upstream; lebih besar dianggap bukan envelope. */
export const MAX_UPSTREAM_ERROR_BYTES = 64 * 1024;

const isText = (v: unknown): v is string => typeof v === "string";

/**
 * Isi galat upstream yang dibangun ulang hanya dari `metadata.rc` dan `metadata.errors` (`field`, `message`, `code`),
 * atau `null` bila isi bukan envelope ADR-034 yang sah untuk `status`: kode harus terdaftar untuk status itu (`0000`
 * tidak pernah), pesan berupa teks, dan setiap butir `errors` lengkap dan di dalam [`UPSTREAM_ERRORS_LIMITS`]. Pesan
 * diganti pesan registry untuk kode itu (pesan backend juga statis per kode, jadi tidak ada yang hilang). Kunci lain
 * tidak pernah diteruskan.
 */
export function rebuildEnvelopeError(body: string, status: number): string | null {
  let v: unknown;
  try {
    v = JSON.parse(body);
  } catch {
    return null;
  }
  const m = (v as { metadata?: unknown } | null)?.metadata;
  if (typeof m !== "object" || m === null) return null;
  const { rc, message, errors } = m as { rc?: unknown; message?: unknown; errors?: unknown };
  if (!isText(rc) || !/^[0-9]{4}$/.test(rc) || !isText(message) || message === "") return null;
  const registered = Object.hasOwn(ERROR_CODES, rc) ? ERROR_CODES[rc] : undefined;
  if (registered?.http !== status) return null;
  const metadata: { rc: string; message: string; errors?: { field: string; message: string; code: string }[] } = {
    rc,
    message: registered.message,
  };
  if (errors !== undefined) {
    if (!Array.isArray(errors) || errors.length > UPSTREAM_ERRORS_LIMITS.count) return null;
    const list: { field: string; message: string; code: string }[] = [];
    for (const e of errors as unknown[]) {
      const { field, message: msg, code } = (typeof e === "object" && e !== null ? e : {}) as Record<string, unknown>;
      if (!isText(field) || !isText(msg) || !isText(code)) return null;
      if (!UPSTREAM_ERRORS_LIMITS.field.test(field) || !UPSTREAM_ERRORS_LIMITS.code.test(code)) return null;
      if (msg === "" || msg.length > UPSTREAM_ERRORS_LIMITS.messageLength || hasUnsafeChar(msg)) return null;
      list.push({ field, message: msg, code });
    }
    metadata.errors = list;
  }
  return JSON.stringify({ metadata, data: {} });
}

/**
 * Isi pengganti untuk galat upstream tanpa envelope (isi bawaan proxy atau kerangka, ADR-034). Status upstream
 * dipertahankan dengan kode yang terdaftar untuk status itu; 405 menjadi 404 (KU-03). Status tanpa baris di
 * registry memakai kode galat umum.
 */
export function upstreamProblem(upstreamStatus: number, headers: Headers): Response {
  const status = upstreamStatus === 405 ? 404 : upstreamStatus;
  const code = UPSTREAM_CODES[status] ?? (status < 500 && status >= 400 ? BFF_CODES.badRequest : BFF_CODES.internal);
  return upstreamError(JSON.stringify({ metadata: { rc: code.rc, message: code.message }, data: {} }), status, headers);
}

/** Respons galat upstream berisi `body` (envelope yang dibentuk BFF) dengan header berkas dibuang. */
export function upstreamError(body: string, status: number, headers: Headers): Response {
  const out = new Headers(headers);
  out.set("Content-Type", "application/json");
  for (const h of ["Content-Disposition", "Content-Language", "ETag", "Last-Modified"]) {
    out.delete(h);
  }
  return new Response(body, { status, headers: out });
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
