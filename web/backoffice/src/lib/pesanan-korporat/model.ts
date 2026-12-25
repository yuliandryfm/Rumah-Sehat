import type { BadgeTone } from "@rs/ui";

export { labelStatusPesanan } from "../mutasi/model.ts";

/** Status pesanan korporat (UP-80) untuk saringan daftar, urutan UP-80. */
export const STATUS_PESANAN = ["awaiting_payment", "paid_awaiting_schedule", "scheduled", "completed", "cancelled"] as const;
export type StatusPesanan = (typeof STATUS_PESANAN)[number];

/** Nilai `?status` dari URL yang dikenal; selain itu `undefined` (semua status, tidak menebak). */
export function saringanStatusDariUrl(nilai: string | string[] | undefined): StatusPesanan | undefined {
  return typeof nilai === "string" && (STATUS_PESANAN as readonly string[]).includes(nilai) ? (nilai as StatusPesanan) : undefined;
}

/** Panjang pencarian nomor pesanan paling banyak: sepanjang nomor penuh `PK-YYMMDD-XXXXXX` (TD-850, sama dengan server). */
export const PANJANG_CARI_NOMOR_MAKS = 16;

/**
 * Teks pencarian nomor pesanan yang diterima server (TD-850): kosong, atau huruf dan angka ASCII serta tanda hubung,
 * paling banyak {@link PANJANG_CARI_NOMOR_MAKS} karakter setelah spasi di tepi dibuang. Di luar itu server menjawab
 * 422, jadi teks yang pasti ditolak tidak dikirim.
 */
export const cariNomorSah = (teks: string): boolean => {
  const t = teks.trim();
  return t.length <= PANJANG_CARI_NOMOR_MAKS && /^[A-Za-z0-9-]*$/.test(t);
};

/** Status integrasi klinik persis DD A5.1 (US-1405): Belum, Uji, Aktif, Terganggu, Nonaktif. Tidak dikenal tampil apa adanya. */
const STATUS_INTEGRASI: Readonly<Record<string, string>> = {
  not_started: "Belum",
  testing: "Uji",
  active: "Aktif",
  disrupted: "Terganggu",
  inactive: "Nonaktif",
};

export const labelStatusIntegrasi = (s: string): string => STATUS_INTEGRASI[s] ?? "Belum diketahui";

/**
 * Penanda penerusan pesanan ke sistem klinik (TD-740(f)). Hanya integrasi Aktif yang terkonfigurasi yang diteruskan otomatis
 * (keputusan server, `forwarded_automatically`); selain itu
 * penanda peringatan. Teks netral: tidak menyebut proses penanganan karena belum ditetapkan dokumen (PT-74).
 */
export function penandaPenerusan(otomatis: boolean): { readonly label: string; readonly tone: BadgeTone } {
  return otomatis ? { label: "Diteruskan otomatis", tone: "success" } : { label: "Tidak diteruskan otomatis", tone: "warning" };
}

/** Sebab perubahan jadwal (KEPUTUSAN-1791); catatan internal Ruang Sehat, tidak tampil ke HR atau peserta. */
export const SEBAB_UBAH_JADWAL = ["clinic_declined", "company_request"] as const;
export type SebabUbahJadwal = (typeof SEBAB_UBAH_JADWAL)[number];

const LABEL_SEBAB: Readonly<Partial<Record<string, string>>> = {
  clinic_declined: "Klinik menolak atau tidak dapat melaksanakan",
  company_request: "Permintaan perusahaan",
};

/** Label sebab perubahan jadwal; kode tidak dikenal = "Sebab tidak dikenal". */
export const labelSebabUbahJadwal = (s: string): string => LABEL_SEBAB[s] ??"Sebab tidak dikenal";

/**
 * Penanda tindak lanjut penerusan (US-1917 AC2, TD-740(a)): pesan terakhir ke klinik dihentikan tanpa diterima, atau gagal
 * terus sedikitnya 30 menit (ADR-014 butir 4). Tanpa masalah = `null`; kode tidak dikenal tetap ditandai (gagal-tertutup).
 */
export function penandaTindakLanjut(issue: string | null | undefined): { readonly label: string; readonly keterangan: string } | null {
  if (issue === null || issue === undefined) return null;
  if (issue === "delivery_failing") return { label: "Perlu tindak lanjut", keterangan: "Klinik belum menerima pesan sejak 30 menit atau lebih" };
  if (issue === "delivery_abandoned") return { label: "Perlu tindak lanjut", keterangan: "Pesan ke klinik dihentikan tanpa diterima" };
  return { label: "Perlu tindak lanjut", keterangan: "Penerusan ke klinik bermasalah" };
}

/** Integrasi klinik pelaksana dari API: status DD A5.1 dan konfigurasi keluar (URL webhook + klien integrasi aktif). */
export interface IntegrasiKlinik {
  readonly status: string;
  readonly outbound_configured: boolean;
  readonly forwarded_automatically: boolean;
}

/** Status integrasi Aktif tetapi konfigurasi keluar belum ada (pesanan tidak masuk antrean kirim). */
const aktifTanpaKonfigurasi = (i: IntegrasiKlinik): boolean => i.status === "active" && !i.outbound_configured;

/** Keterangan singkat di bawah penanda: status integrasi, atau "Integrasi belum dikonfigurasi" bila Aktif tanpa konfigurasi. */
export function keteranganIntegrasi(i: IntegrasiKlinik): string {
  return aktifTanpaKonfigurasi(i) ? "Integrasi belum dikonfigurasi" : `Integrasi: ${labelStatusIntegrasi(i.status)}`;
}

/** Kalimat pemberitahuan pesanan yang tidak diteruskan otomatis (detail dan layar penjadwalan). */
export function teksTanpaIntegrasi(klinik: string, i: IntegrasiKlinik): string {
  const sebab = aktifTanpaKonfigurasi(i)
    ? `Integrasi ${klinik} berstatus Aktif tetapi belum dikonfigurasi (alamat penerima pesan atau klien integrasi belum aktif).`
    : `Status integrasi ${klinik}: ${labelStatusIntegrasi(i.status)}.`;
  return `${sebab} Pesanan ini dan jadwalnya tidak diteruskan otomatis ke sistem klinik. Hubungi klinik secara manual dan kirimkan daftar peserta.`;
}

/**
 * Selisih UTC zona waktu Indonesia (tanpa musim panas) untuk menyusun waktu mulai RFC 3339 dari isian tanggal dan jam di
 * zona klinik (AB-40). Zona lain tidak ditebak.
 */
const OFFSET_ZONA: Readonly<Record<string, { readonly offset: string; readonly label: string }>> = {
  "Asia/Jakarta": { offset: "+07:00", label: "WIB" },
  "Asia/Pontianak": { offset: "+07:00", label: "WIB" },
  "Asia/Makassar": { offset: "+08:00", label: "WITA" },
  "Asia/Jayapura": { offset: "+09:00", label: "WIT" },
};

/** Singkatan zona (WIB/WITA/WIT); zona tidak dikenal tampil nama IANA-nya. */
export const labelZona = (zona: string): string => OFFSET_ZONA[zona]?.label ?? zona;

/** Zona jadwal dapat dipakai di isian (zona Indonesia yang dikenal). */
export const zonaDikenal = (zona: string): boolean => Object.hasOwn(OFFSET_ZONA, zona);

/**
 * Waktu mulai RFC 3339 dari tanggal `YYYY-MM-DD` dan jam `HH:MM` di zona klinik, misalnya `2027-01-20T09:00:00+08:00`.
 * Isian tidak lengkap, bentuk salah, atau zona tidak dikenal = `null`.
 */
export function susunWaktuMulai(tanggal: string, jam: string, zona: string): string | null {
  const z = OFFSET_ZONA[zona];
  if (z === undefined || !/^\d{4}-\d{2}-\d{2}$/.test(tanggal) || !/^\d{2}:\d{2}$/.test(jam)) return null;
  const [t, b, h] = tanggal.split("-").map(Number);
  const [j, m] = jam.split(":").map(Number);
  if (t === undefined || b === undefined || h === undefined || j === undefined || m === undefined || j > 23 || m > 59) return null;
  // Tanggal mustahil (mis. 31 Februari) tidak digeser ke bulan berikutnya.
  const cek = new Date(Date.UTC(t, b - 1, h));
  if (cek.getUTCFullYear() !== t || cek.getUTCMonth() !== b - 1 || cek.getUTCDate() !== h) return null;
  const iso = `${tanggal}T${jam}:00${z.offset}`;
  return Number.isNaN(new Date(iso).getTime()) ? null : iso;
}

/** Tanggal dan jam di zona lokasi: `"Senin, 11 Januari 2027 · 10.00 WITA"`. Tidak dapat dibaca = `"-"`. */
export function formatJadwal(iso: string, zona: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "-";
  try {
    const tanggal = new Intl.DateTimeFormat("id-ID", { timeZone: zona, weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(d);
    const jam = new Intl.DateTimeFormat("id-ID", { timeZone: zona, hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(d).replace(":", ".");
    return `${tanggal} · ${jam} ${labelZona(zona)}`;
  } catch {
    return "-";
  }
}

/** Lokasi pelaksanaan (KR-25, sama dengan web korporat); kode tidak dikenal = "-". */
export const labelLokasi = (l: string): string => (l === "onsite" ? "On-site (di kantor perusahaan)" : l === "partner_site" ? "Di rekanan" : "-");

export const rutePesanan = (id: string): string => `/pesanan-korporat/${encodeURIComponent(id)}`;

/** Label status kehadiran peserta (US-1912; "Hadir" = datang dan pemeriksaan dimulai pada hari layanan, KEPUTUSAN-1788). */
export const LABEL_STATUS_KEHADIRAN: Readonly<Record<string, { readonly label: string; readonly tone: BadgeTone }>> = {
  attended: { label: "Hadir", tone: "success" },
  absent: { label: "Tidak hadir", tone: "danger" },
  not_recorded: { label: "Belum dicatat", tone: "neutral" },
};

export function labelStatusKehadiran(status: string): { readonly label: string; readonly tone: BadgeTone } {
  return (Object.hasOwn(LABEL_STATUS_KEHADIRAN, status) ? LABEL_STATUS_KEHADIRAN[status] : undefined) ?? { label: "Status belum diketahui", tone: "neutral" };
}

/** Pencatat kehadiran berlaku. */
export const labelPencatatKehadiran = (pencatat: string | null | undefined): string =>
  pencatat === "partner" ? "Sistem klinik" : pencatat === "backoffice" ? "Layanan Pelanggan" : "-";

/**
 * Kesimpulan kelaikan yang dicatat Layanan Pelanggan dari laporan klinik (KEPUTUSAN-1789; teks sama dengan web korporat).
 * Label netral: tanpa warna atau ikon yang menyiratkan penilaian kesehatan (brief KR-39). Daftar final menunggu PT-65.
 */
export const PILIHAN_KESIMPULAN_HASIL = [
  { value: "fit", label: "Fit" },
  { value: "fit_with_notes", label: "Fit dengan catatan" },
  { value: "temporarily_unfit", label: "Tidak fit sementara" },
] as const;

export function labelKesimpulanHasil(kesimpulan: string): string {
  return PILIHAN_KESIMPULAN_HASIL.find((p) => p.value === kesimpulan)?.label ?? "-";
}
