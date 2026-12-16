/** Rute detail invoice (KR-28) dengan ID atau nomor invoice; di-encode supaya tidak pernah membentuk jalur lain. */
export const ruteInvoice = (rujukan: string): string => `/tagihan/${encodeURIComponent(rujukan)}`;

/** ID invoice (UUID) atau nomor invoice `IV-YYMMDD-XXXXXX` (KEPUTUSAN-1320); selain itu tidak pernah diteruskan ke API. */
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NOMOR = /^IV-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
export const rujukanSah = (rujukan: string): boolean => UUID.test(rujukan) || NOMOR.test(rujukan);

/** Referensi pembayaran `KP-YYMMDD-XXXXXX` (ADR-036 butir 6, alfabet sama dengan nomor invoice); selain itu tidak diteruskan. */
const REFERENSI_BAYAR = /^KP-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
export const referensiBayarSah = (referensi: string): boolean => REFERENSI_BAYAR.test(referensi);

/**
 * Tampilan rekening tujuan di detail invoice: bank, pemilik, dan nomor rekening LENGKAP dari salinan invoice (PRD US-1909
 * AC1; `[USER]` Telegram 2026-12-06, KEPUTUSAN-1392, mengganti penanda brief KR-28). Bila keputusan itu berubah, cukup ubah
 * nilai ini menjadi `false` (satu baris, KEPUTUSAN-1375).
 */
export const TAMPILKAN_REKENING_LENGKAP = true;

/** Penanda pengganti rekening bila {@link TAMPILKAN_REKENING_LENGKAP} = `false` (brief KR-29: "[rekening tujuan]"). */
export const PENANDA_REKENING = "[rekening tujuan]";

/**
 * Teks layar KR-24 "Pesanan dibuat dan invoice terbit" (brief web korporat, `[USULAN-DESAIN]`). DRAF: susunan langkah
 * dan kalimat belum ditinjau user/copywriter (TD-471). Satu-satunya tempat teks ini.
 */
export const TEKS_PESANAN_DIBUAT = {
  judul: "Pesanan dibuat dan invoice terbit",
  pengantar: "Pesanan Anda tersimpan dengan harga terkunci. Invoice sudah terbit dan juga dikirim ke email Anda.",
  langkah: ["Bayar invoice sebelum jatuh tempo.", "Periksa daftar peserta pesanan.", "Menunggu jadwal pelaksanaan."],
} as const;
