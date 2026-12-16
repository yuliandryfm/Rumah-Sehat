import type { BadgeTone } from "@rs/ui";
import type { StatusInvoice, StatusPesanan } from "./klien.ts";

/**
 * Nama status pesanan persis seperti PRD (UP-80, US-1906 AC2) dan nada badge usulan brief web korporat KR-25
 * (`[USULAN-DESAIN]`): Menunggu pembayaran = peringatan; Lunas, menunggu jadwal = info; Terjadwal = info;
 * Selesai = sukses; Dibatalkan = netral; Ditutup manual (US-1925 AC9, UP-80 CR-057) = netral seperti Dibatalkan. Badge
 * selalu bersimbol dan bertulisan (A1), bukan warna saja.
 */
export const LABEL_STATUS_PESANAN: Record<StatusPesanan, { readonly label: string; readonly tone: BadgeTone }> = {
  awaiting_payment: { label: "Menunggu pembayaran", tone: "warning" },
  paid_awaiting_schedule: { label: "Lunas, menunggu jadwal", tone: "info" },
  scheduled: { label: "Terjadwal", tone: "info" },
  completed: { label: "Selesai", tone: "success" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
  closed_manually: { label: "Ditutup manual", tone: "neutral" },
};

/** Status yang belum dikenal klien (mis. nilai baru dari server): tidak ditebak, tampil netral. */
export const STATUS_TIDAK_DIKENAL = { label: "Status belum diketahui", tone: "neutral" } as const;

export function labelStatusPesanan(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return Object.hasOwn(LABEL_STATUS_PESANAN, status)
    ? LABEL_STATUS_PESANAN[status as StatusPesanan]
    : STATUS_TIDAK_DIKENAL;
}

/**
 * Nama status invoice persis seperti PRD (UP-80, US-1909): Terbit, Lunas, Lewat jatuh tempo, Dibatalkan. Nada badge
 * mengikuti pola status pesanan (`[USULAN-DESAIN]`): Terbit = peringatan (menunggu pembayaran), Lunas = sukses, Lewat
 * jatuh tempo = bahaya, Dibatalkan = netral. Status tidak dikenal tampil netral, tidak ditebak.
 */
export const LABEL_STATUS_INVOICE: Record<StatusInvoice, { readonly label: string; readonly tone: BadgeTone }> = {
  issued: { label: "Terbit", tone: "warning" },
  paid: { label: "Lunas", tone: "success" },
  overdue: { label: "Lewat jatuh tempo", tone: "danger" },
  cancelled: { label: "Dibatalkan", tone: "neutral" },
};

export function labelStatusInvoice(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return Object.hasOwn(LABEL_STATUS_INVOICE, status)
    ? LABEL_STATUS_INVOICE[status as StatusInvoice]
    : STATUS_TIDAK_DIKENAL;
}

const BULAN = [
  "Januari",
  "Februari",
  "Maret",
  "April",
  "Mei",
  "Juni",
  "Juli",
  "Agustus",
  "September",
  "Oktober",
  "November",
  "Desember",
] as const;

/** Tanggal kalender `YYYY-MM-DD` dari server (sudah WIB) menjadi `20 Desember 2026`; format lain tampil apa adanya. */
export function formatTanggal(tanggal: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(tanggal);
  if (m === null) return tanggal;
  const [, tahun, bulan, hari] = m;
  const nama = BULAN[Number(bulan) - 1];
  if (tahun === undefined || hari === undefined || nama === undefined) return tanggal;
  return `${String(Number(hari))} ${nama} ${tahun}`;
}

/** Lokasi pelaksanaan (KR-25: "On-site/Di rekanan"; US-1906 AC1); kode tidak dikenal = "-". */
export function labelLokasi(lokasi: string): string {
  if (lokasi === "onsite") return "On-site (di kantor perusahaan)";
  if (lokasi === "partner_site") return "Di rekanan";
  return "-";
}

/**
 * Singkatan zona waktu Indonesia untuk zona IANA lokasi pelaksanaan (AB-40: jam tampil di zona lokasi, misalnya
 * "10.00 WITA"). Zona lain tidak ditebak: tampil nama IANA-nya.
 */
export const ZONA_INDONESIA: Readonly<Record<string, string>> = {
  "Asia/Jakarta": "WIB",
  "Asia/Pontianak": "WIB",
  "Asia/Makassar": "WITA",
  "Asia/Jayapura": "WIT",
};

/** Label zona untuk teks jadwal; zona tidak dikenal tampil apa adanya. */
export const labelZona = (zona: string): string => (Object.hasOwn(ZONA_INDONESIA, zona) ? (ZONA_INDONESIA[zona] ?? zona) : zona);

/**
 * Tanggal dan jam pelaksanaan di zona lokasi (US-1911 AC1, AB-40): `{ tanggal: "Senin, 11 Januari 2027", jam:
 * "10.00 WITA" }`. Waktu atau zona yang tidak dapat dibaca = `null` (tidak ditebak).
 */
export function formatJadwal(iso: string, zona: string): { readonly tanggal: string; readonly jam: string } | null {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  try {
    const tanggal = new Intl.DateTimeFormat("id-ID", {
      timeZone: zona,
      weekday: "long",
      day: "numeric",
      month: "long",
      year: "numeric",
    }).format(d);
    const jam = new Intl.DateTimeFormat("id-ID", {
      timeZone: zona,
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    })
      .format(d)
      .replace(":", ".");
    return { tanggal, jam: `${jam} ${labelZona(zona)}` };
  } catch {
    return null;
  }
}

/** Jumlah peserta untuk teks, misalnya `25 orang`. */
export const teksJumlahPeserta = (n: number): string => `${String(n)} orang`;

/** Rute detail pesanan; ID di-encode supaya tidak pernah membentuk jalur lain. */
export const rutePesanan = (id: string): string => `/pesanan/${encodeURIComponent(id)}`;

/** Rute layar KR-24 "Pesanan dibuat dan invoice terbit" setelah konfirmasi sukses (TD-382). */
export const rutePesananDibuat = (id: string): string => `${rutePesanan(id)}/dibuat`;

/** Wizard pesanan dari langkah 1 (tombol "Buat pesanan", CR-051 U-8a). */
export const RUTE_BUAT_PESANAN = "/pesanan/baru";

/** Wizard pesanan langsung di langkah 2 dengan paket katalog terpilih (KR-22, CR-051 U-8a); ID di-encode. */
export const ruteBuatPesanan = (paketId: string): string => `${RUTE_BUAT_PESANAN}?paket=${encodeURIComponent(paketId)}`;

/**
 * Wizard pesanan pengganti (US-1920 AC2, KEPUTUSAN-1435): paket, lokasi, dan pilihan peserta pesanan yang dibatalkan
 * diisikan ulang; harga dan peserta dihitung ulang. ID di-encode.
 */
export const ruteBuatPengganti = (pesananId: string): string =>
  `${RUTE_BUAT_PESANAN}?pengganti=${encodeURIComponent(pesananId)}`;

/** Status pesanan yang masih dapat dibatalkan HR di web (US-1920 AC1, AC3): hanya Menunggu pembayaran. */
export const bisaDibatalkan = (status: string): boolean => status === "awaiting_payment";

/** Tab peserta detail pesanan (KR-26, CR-051 §6.3): snapshot peserta saat konfirmasi. */
export const rutePesertaPesanan = (id: string): string => `${rutePesanan(id)}/peserta`;

/** Tab Kehadiran detail pesanan (US-1912). */
export const ruteKehadiranPesanan = (id: string): string => `${rutePesanan(id)}/kehadiran`;

/** Label status kehadiran (US-1912 AC1; definisi "Hadir" KEPUTUSAN-1788). Status tak dikenal = netral. */
export const LABEL_STATUS_KEHADIRAN: Readonly<Record<string, { readonly label: string; readonly tone: BadgeTone }>> = {
  attended: { label: "Hadir", tone: "success" },
  absent: { label: "Tidak hadir", tone: "danger" },
  not_recorded: { label: "Belum dicatat", tone: "neutral" },
};

export function labelStatusKehadiran(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return Object.hasOwn(LABEL_STATUS_KEHADIRAN, status) ? (LABEL_STATUS_KEHADIRAN[status] ?? STATUS_TIDAK_DIKENAL) : STATUS_TIDAK_DIKENAL;
}

/** Kehadiran dapat direkap untuk pesanan Terjadwal atau Selesai (US-1912 AC1). */
export const adaRekapKehadiran = (status: string): boolean => status === "scheduled" || status === "completed";

/** Nama langkah wizard pesanan (CR-051 U-8a, KEPUTUSAN-1417), urut. */
export const LANGKAH_WIZARD = ["Layanan", "Lokasi", "Peserta", "Ringkasan"] as const;

/**
 * Penanda jumlah peserta terhadap batas paket (US-1906 AC1e). Kurang dari minimum tetap boleh dipesan dan ditagih
 * sebanyak minimum (KEPUTUSAN-737); lebih dari maksimum tidak dapat dilanjutkan (server `3121`).
 */
export const LABEL_STATUS_JUMLAH: Record<string, { readonly label: string; readonly tone: BadgeTone }> = {
  below_minimum: { label: "Kurang dari minimum layanan", tone: "warning" },
  within_range: { label: "Sesuai batas layanan", tone: "success" },
  above_maximum: { label: "Melebihi maksimum layanan", tone: "danger" },
};

/** Tarif dari basis poin (100 = 1%), misalnya `11%` atau `11,5%`; nilai dari server, tidak ditebak. */
export function teksTarif(bp: number): string {
  const utuh = Math.trunc(bp / 100);
  const sisa = bp % 100;
  if (sisa === 0) return `${String(utuh)}%`;
  return `${String(utuh)},${String(sisa).padStart(2, "0").replace(/0$/, "")}%`;
}

/** Label baris pajak (AB-10a, KEPUTUSAN-675): "Pajak PPN (11%)", atau "Pajak PPN (bebas PPN)" untuk layanan bebas PPN. */
export function labelBarisPajak(perlakuan: string, tarifBp: number): string {
  return perlakuan === "exempt" ? "Pajak PPN (bebas PPN)" : `Pajak PPN (${teksTarif(tarifBp)})`;
}

/** Status satu baris PPN per pihak di ringkasan (CR-057 Paket 1B, US-1906 AC1 Q3 = A). */
export type StatusPpnPihak = "charged" | "not_charged";

/**
 * Label baris PPN per pihak: dikenakan dengan tarif, atau "tidak dikenakan" yang netral. Alasannya (status PKP pihak
 * atau pembebasan) tidak ditampilkan ke HR (review B-1 CR-057 Paket 1, ADR-036 butir 3).
 */
export function labelPpnPihak(pihak: "klinik" | "ruang_sehat", status: StatusPpnPihak, tarifBp: number): string {
  const nama = pihak === "klinik" ? "PPN klinik" : "PPN Ruang Sehat";
  if (status === "not_charged") return `${nama} (tidak dikenakan)`;
  return `${nama} (${teksTarif(tarifBp)})`;
}

/** Batas panjang alamat on-site (server: 1-500 karakter). */
export const PANJANG_ALAMAT_MAKS = 500;

/**
 * Teks kotak centang syarat pemesanan (KR-23). DUMMY atas keputusan user B (KEPUTUSAN-1224): kalimat netral tanpa
 * aturan bisnis; wajib diganti teks yang disetujui legal sebelum produksi (TD-381). Satu-satunya tempat teks ini.
 */
export const TEKS_SYARAT_PEMESANAN = "Saya menyetujui syarat dan ketentuan pemesanan layanan korporat Ruang Sehat.";
