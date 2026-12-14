import type { BackofficeComponents } from "@rs/api-client";

type S = BackofficeComponents["schemas"];
export type ItemPermintaan = S["DsrStaffSummaryDto"];
export type DetailPermintaan = S["DsrStaffDetailDto"];
export type AngkaAntrean = S["DsrQueueCountsDto"];
export type StatusPermintaan = S["DsrStatusDto"];
export type JenisPermintaan = S["DataSubjectRequestType"];
export type TandaBatas = S["DsrUrgencyDto"];
export type AlasanTolak = S["RejectionReason"];
/** Kelompok status antrean (parameter `status` API, enum inline di spesifikasi). */
export type KelompokStatus = "open" | "received" | "in_progress" | "completed" | "rejected";

/** Nama status persis seperti di PRD US-1602 AC1 dan DD A17.2. */
export const LABEL_STATUS: Record<StatusPermintaan, string> = {
  received: "Diterima",
  in_progress: "Diproses",
  completed: "Selesai",
  rejected: "Ditolak",
};

export const NADA_STATUS: Record<StatusPermintaan, "info" | "warning" | "success" | "neutral" | "danger"> = {
  received: "info",
  in_progress: "warning",
  completed: "success",
  rejected: "neutral",
};

/** Tujuh jenis permintaan, nama persis seperti PRD US-1602 AC1. */
export const LABEL_JENIS: Record<JenisPermintaan, string> = {
  information: "Informasi",
  access_copy: "Akses dan salinan",
  rectification: "Perbaikan",
  erasure: "Penghapusan",
  restriction: "Penundaan atau pembatasan",
  objection: "Keberatan",
  portability: "Portabilitas",
};

export const URUTAN_JENIS: readonly JenisPermintaan[] = ["information", "access_copy", "rectification", "erasure", "restriction", "objection", "portability"];

export const PILIHAN_STATUS: readonly { readonly nilai: KelompokStatus; readonly label: string }[] = [
  { nilai: "open", label: "Belum selesai" },
  { nilai: "received", label: "Diterima" },
  { nilai: "in_progress", label: "Diproses" },
  { nilai: "completed", label: "Selesai" },
  { nilai: "rejected", label: "Ditolak" },
];

export const LABEL_TANDA: Record<TandaBatas, string> = {
  on_track: "Sesuai jadwal",
  urgent: "Mendesak",
  overdue: "Lewat batas",
  closed: "Selesai diputuskan",
};

export const NADA_TANDA: Record<TandaBatas, "success" | "warning" | "danger" | "neutral"> = {
  on_track: "success",
  urgent: "warning",
  overdue: "danger",
  closed: "neutral",
};

/**
 * Kode alasan penolakan (API `RejectionReason`). Kategori teknis usulan implementasi (PRD tidak menetapkan daftarnya);
 * alasan lengkap selalu ditulis di tanggapan kepada pasien.
 */
export const LABEL_ALASAN: Record<AlasanTolak, string> = {
  insufficient_information: "Informasi dalam permintaan tidak cukup",
  duplicate_request: "Sama dengan permintaan lain",
  legal_retention_obligation: "Data wajib disimpan menurut kewajiban hukum",
  legal_exception: "Pengecualian menurut peraturan perundang-undangan",
  other: "Alasan lain",
};

/** Label kode alasan dari riwayat (kode tak dikenal ditampilkan apa adanya). */
export function labelAlasan(kode: string): string {
  return (LABEL_ALASAN as Readonly<Record<string, string | undefined>>)[kode] ?? kode;
}

export const URUTAN_ALASAN: readonly AlasanTolak[] = [
  "insufficient_information",
  "duplicate_request",
  "legal_retention_obligation",
  "legal_exception",
  "other",
];

export const LABEL_PELAKU: Record<string, string> = {
  patient: "Pasien",
  rs_admin: "Petugas PDP",
};

/** Batas tanggapan (karakter), sama dengan validasi API. */
export const BATAS_TANGGAPAN = 4000;

/**
 * Catatan per jenis untuk Petugas PDP saat memutuskan. Hanya menjelaskan apa yang dilakukan dan belum dilakukan sistem
 * di rilis ini; tidak mengubah aturan (API tetap memutuskan).
 */
export const CATATAN_JENIS: Partial<Record<JenisPermintaan, string>> = {
  erasure:
    "Penghapusan belum dapat dinyatakan Selesai sampai aturan retensi per jenis data ditetapkan. Anda dapat menolak dengan alasan kewajiban simpan, atau membiarkan permintaan tetap Diproses.",
  access_copy: "Salinan data otomatis belum tersedia di rilis ini. Tuliskan di tanggapan bagaimana salinan diberikan kepada pasien.",
  portability: "Salinan data otomatis belum tersedia di rilis ini. Tuliskan di tanggapan bagaimana data diberikan kepada pasien.",
  rectification: "Perubahan data dari halaman ini belum tersedia. Lakukan perbaikan lewat proses yang berlaku, lalu tuliskan hasilnya di tanggapan.",
  restriction: 'Status akun "Pemrosesan dibatasi" belum dapat diterapkan dari halaman ini. Tuliskan tindak lanjutnya di tanggapan.',
  objection: 'Status akun "Pemrosesan dibatasi" belum dapat diterapkan dari halaman ini. Tuliskan tindak lanjutnya di tanggapan.',
};

/** Jenis yang tidak dapat dinyatakan Selesai (API menolak 422 `erasure_blocked`). */
export function bolehSelesai(jenis: JenisPermintaan): boolean {
  return jenis !== "erasure";
}

/**
 * Sisa waktu yang dibaca manusia dari detik (dari server). Negatif = sudah lewat. Dibulatkan ke bawah per jam; di bawah
 * satu jam ditulis menit.
 */
export function formatSisa(detik: number | null | undefined): string {
  if (detik === null || detik === undefined) return "-";
  const lewat = detik <= 0;
  const mutlak = Math.abs(detik);
  const jamTotal = Math.floor(mutlak / 3600);
  const hari = Math.floor(jamTotal / 24);
  const jam = jamTotal % 24;
  let teks: string;
  if (jamTotal === 0) {
    const menit = Math.max(1, Math.floor(mutlak / 60));
    teks = `${String(menit)} menit`;
  } else if (hari === 0) {
    teks = `${String(jam)} jam`;
  } else {
    teks = jam === 0 ? `${String(hari)} hari` : `${String(hari)} hari ${String(jam)} jam`;
  }
  return lewat ? `Lewat ${teks}` : `Sisa ${teks}`;
}

const NOMOR = /^DS-\d{6}-[0-9A-HJKMNP-TV-Z]{6}$/;
/** Nomor permintaan sah setelah dinormalkan (huruf besar, tanpa spasi tepi). */
export function nomorSah(v: string): boolean {
  return NOMOR.test(v.trim().toUpperCase());
}

/** Waktu selalu berlabel WIB, format tetap supaya tidak bergantung zona peramban. */
export function formatWib(iso: string | null | undefined): string {
  if (iso === null || iso === undefined) return "-";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  const bagian = new Intl.DateTimeFormat("id-ID", {
    timeZone: "Asia/Jakarta",
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(d);
  return `${bagian} WIB`;
}
