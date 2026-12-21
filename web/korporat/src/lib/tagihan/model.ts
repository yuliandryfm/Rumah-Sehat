/** Rute detail invoice (KR-28) dengan ID atau nomor invoice; di-encode supaya tidak pernah membentuk jalur lain. */
export const ruteInvoice = (rujukan: string): string => `/tagihan/${encodeURIComponent(rujukan)}`;

/** ID invoice (UUID) atau nomor invoice `IV-YYMMDD-XXXXXX` (KEPUTUSAN-1320); selain itu tidak pernah diteruskan ke API. */
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NOMOR = /^IV-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
export const rujukanSah = (rujukan: string): boolean => UUID.test(rujukan) || NOMOR.test(rujukan);

/** Referensi pembayaran `KP-YYMMDD-XXXXXX` (ADR-036 butir 6, alfabet sama dengan nomor invoice); selain itu tidak diteruskan. */
const REFERENSI_BAYAR = /^KP-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
export const referensiBayarSah = (referensi: string): boolean => REFERENSI_BAYAR.test(referensi);

/** Peran Ruang Sehat di invoice atas nama klinik (US-1909 AC1, ADR-036 butir 3); sama dengan kalimat di PDF invoice. */
export const TEKS_PERAN_RUANG_SEHAT = "Ruang Sehat bertindak sebagai platform dan penagih lewat payment gateway.";

/** Keterangan wajib invoice (US-1909 AC1); faktur pajak diterbitkan klinik di luar aplikasi (US-1926). */
export const TEKS_BUKAN_FAKTUR_PAJAK = "Dokumen ini bukan Faktur Pajak.";

/**
 * Arahan invoice lewat jatuh tempo (US-1909 AC9, PB-26): tidak ada tombol Bayar; HR menghubungi Layanan Pelanggan supaya
 * Keuangan menerbitkan invoice pengganti dengan jatuh tempo baru (AC2). Kanal kontak Layanan Pelanggan `[TIDAK DIKETAHUI]`
 * (TD-599), jadi tidak ada nomor atau alamat yang dikarang. Invoice tidak memuat rekening tujuan (US-1909 AC7).
 */
export const TEKS_LEWAT_JATUH_TEMPO = {
  judul: "Invoice sudah lewat jatuh tempo",
  isi: "Invoice ini tidak dapat dibayar lagi. Hubungi Layanan Pelanggan Ruang Sehat untuk meminta invoice pengganti dengan jatuh tempo baru.",
} as const;

/**
 * Teks layar KR-24 "Pesanan dibuat dan invoice terbit" (brief web korporat, `[USULAN-DESAIN]`). DRAF: susunan langkah
 * dan kalimat belum ditinjau user/copywriter (TD-471). Satu-satunya tempat teks ini.
 */
export const TEKS_PESANAN_DIBUAT = {
  judul: "Pesanan dibuat dan invoice terbit",
  pengantar: "Pesanan Anda tersimpan dengan harga terkunci. Invoice sudah terbit dan juga dikirim ke email Anda.",
  langkah: ["Bayar invoice sebelum jatuh tempo.", "Periksa daftar peserta pesanan.", "Menunggu jadwal pelaksanaan."],
} as const;
