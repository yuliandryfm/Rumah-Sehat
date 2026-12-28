import type { BadgeTone } from "@rs/ui";
import type { JumlahStatusPesanan, StatusInvoice, StatusPesanan } from "./klien.ts";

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

/** Satu tab status di daftar pesanan (TD-854): `kunci` null = Semua. */
export interface TabStatusPesanan {
  readonly kunci: StatusPesanan | null;
  readonly label: string;
  readonly jumlah: number;
}

/** Urutan tab mockup pesanan (Semua lalu urutan UP-80); Ditutup manual tidak ada di mockup (lihat {@link tabStatusPesanan}). */
const URUTAN_TAB_STATUS = ["awaiting_payment", "paid_awaiting_schedule", "scheduled", "completed", "cancelled"] as const satisfies readonly StatusPesanan[];

/**
 * Tab status daftar pesanan (TD-854, mockup pesanan): Semua, Menunggu pembayaran, Lunas, menunggu jadwal, Terjadwal,
 * Selesai, Dibatalkan, selalu tampil walau jumlahnya 0 (seperti mockup). "Ditutup manual" (UP-80 CR-057, sesudah mockup)
 * hanya tampil bila ada pesanannya atau sedang dipilih, supaya tab mockup tidak bertambah untuk kasus yang jarang.
 */
export function tabStatusPesanan(jumlah: JumlahStatusPesanan, aktif: StatusPesanan | null): readonly TabStatusPesanan[] {
  const tab: TabStatusPesanan[] = [{ kunci: null, label: "Semua", jumlah: jumlah.total }];
  for (const k of URUTAN_TAB_STATUS) tab.push({ kunci: k, label: LABEL_STATUS_PESANAN[k].label, jumlah: jumlah[k] });
  if (jumlah.closed_manually > 0 || aktif === "closed_manually") {
    tab.push({ kunci: "closed_manually", label: LABEL_STATUS_PESANAN.closed_manually.label, jumlah: jumlah.closed_manually });
  }
  return tab;
}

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

const HARI_PENDEK = ["Min", "Sen", "Sel", "Rab", "Kam", "Jum", "Sab"] as const;
const BULAN_PENDEK = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"] as const;

/**
 * Tanggal kalender `YYYY-MM-DD` dan jam `HH.MM` saat `waktu` di zona `zona` (AB-40). Hanya angka yang diambil dari Intl,
 * nama hari dan bulan disusun sendiri (tidak bergantung data lokal `id-ID` peramban). Waktu tidak sah atau zona tidak
 * dikenal peramban = `null` (tidak ditebak).
 */
export function bagianWaktuDi(waktu: Date, zona: string): { readonly tanggal: string; readonly jam: string } | null {
  if (Number.isNaN(waktu.getTime())) return null;
  try {
    const bagian = new Intl.DateTimeFormat("en-GB", {
      timeZone: zona,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    }).formatToParts(waktu);
    const ambil = (t: Intl.DateTimeFormatPartTypes): string => bagian.find((b) => b.type === t)?.value ?? "";
    const [t, b, h, j, m] = [ambil("year"), ambil("month"), ambil("day"), ambil("hour"), ambil("minute")];
    if (!/^\d{4}$/.test(t) || ![b, h, j, m].every((x) => /^\d{2}$/.test(x))) return null;
    return { tanggal: `${t}-${b}-${h}`, jam: `${j}.${m}` };
  } catch {
    return null;
  }
}

/** Jadwal ringkas untuk baris daftar dan kartu jadwal (zona lokasi, AB-40). */
export interface JadwalPendek {
  /** Nama hari pendek, mis. `Sen`. */
  readonly hari: string;
  /** Tanggal dalam bulan, mis. `11`. */
  readonly tanggalAngka: string;
  /** Nama bulan pendek, mis. `Jan`. */
  readonly bulan: string;
  /** Mis. `Sen, 11 Jan 2027`. */
  readonly tanggalPenuh: string;
  /** Mis. `10.00 WITA`. */
  readonly jam: string;
  /** Tanggal kalender `YYYY-MM-DD` di zona lokasi. */
  readonly tanggalKalender: string;
}

export function formatJadwalPendek(iso: string, zona: string): JadwalPendek | null {
  const w = bagianWaktuDi(new Date(iso), zona);
  if (w === null) return null;
  const [t, b, h] = w.tanggal.split("-").map(Number);
  if (t === undefined || b === undefined || h === undefined) return null;
  const hari = HARI_PENDEK[new Date(Date.UTC(t, b - 1, h)).getUTCDay()];
  const bulan = BULAN_PENDEK[b - 1];
  if (hari === undefined || bulan === undefined) return null;
  return {
    hari,
    tanggalAngka: String(h),
    bulan,
    tanggalPenuh: `${hari}, ${String(h)} ${bulan} ${String(t)}`,
    jam: `${w.jam} ${labelZona(zona)}`,
    tanggalKalender: w.tanggal,
  };
}

/** Isi kolom "Pelaksanaan" (TD-351): jadwal berlaku, atau teks keadaan bila belum/tidak ada jadwal. */
export type Pelaksanaan =
  | { readonly jenis: "jadwal"; readonly jadwal: JadwalPendek }
  | { readonly jenis: "teks"; readonly teks: string };

/**
 * Kolom "Pelaksanaan" daftar pesanan (mockup Beranda arah B: "Menunggu jadwal" untuk pesanan yang belum dijadwalkan):
 * Terjadwal/Selesai dengan jadwal = tanggal dan jam di zona lokasi; Menunggu pembayaran dan Lunas, menunggu jadwal =
 * "Menunggu jadwal"; Dibatalkan dan Ditutup manual = "Tidak dilaksanakan"; selain itu "-" (tidak ditebak).
 */
export function pelaksanaan(status: string, mulai: string | null | undefined, zona: string | null | undefined): Pelaksanaan {
  if ((status === "scheduled" || status === "completed") && typeof mulai === "string" && typeof zona === "string") {
    const jadwal = formatJadwalPendek(mulai, zona);
    return jadwal === null ? { jenis: "teks", teks: "-" } : { jenis: "jadwal", jadwal };
  }
  if (status === "awaiting_payment" || status === "paid_awaiting_schedule") return { jenis: "teks", teks: "Menunggu jadwal" };
  if (status === "cancelled" || status === "closed_manually") return { jenis: "teks", teks: "Tidak dilaksanakan" };
  return { jenis: "teks", teks: "-" };
}

/** Jumlah peserta untuk teks, misalnya `25 orang`. */
export const teksJumlahPeserta = (n: number): string => `${String(n)} orang`;

/**
 * Nomor pesanan yang dibaca manusia (`PK-YYMMDD-XXXXXX`, TD-573, KEPUTUSAN-1883) dari server; kosong (pesanan lama tanpa
 * nomor) = `null`, ditampilkan "-" oleh layar. Nilai tidak dibentuk atau ditebak di klien.
 */
export const nomorPesanan = (p: { readonly order_number?: string | null }): string | null =>
  p.order_number === undefined || p.order_number === null || p.order_number === "" ? null : p.order_number;

/** Panjang teks cari nomor pesanan paling panjang: sepanjang nomor penuh `PK-YYMMDD-XXXXXX` (TD-910, sama dengan server). */
export const PANJANG_CARI_NOMOR_MAKS = 16;

/**
 * Teks cari nomor pesanan dapat dikirim (TD-910): kosong (tanpa saringan), atau setelah spasi di tepi dibuang hanya huruf
 * dan angka ASCII serta tanda hubung, paling banyak {@link PANJANG_CARI_NOMOR_MAKS} karakter. Aturannya sama dengan
 * server (`q` di luar aturan ini dijawab 422), jadi teks yang pasti ditolak tidak dikirim.
 */
export const cariNomorSah = (teks: string): boolean => {
  const t = teks.trim();
  return t.length <= PANJANG_CARI_NOMOR_MAKS && /^[A-Za-z0-9-]*$/.test(t);
};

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

/** Tab Ringkasan hasil detail pesanan (US-1914). */
export const ruteRingkasanHasilPesanan = (id: string): string => `${rutePesanan(id)}/ringkasan-hasil`;

/** Detail ringkasan satu peserta (US-1914 AC2). */
export const ruteDetailRingkasanHasil = (id: string, pesertaId: string): string =>
  `${ruteRingkasanHasilPesanan(id)}/${encodeURIComponent(pesertaId)}`;

/**
 * Teks seragam bila ringkasan tidak dibuka (US-1914 AC2): peserta belum atau tidak lagi menyetujui berbagi, dan ringkasan
 * yang belum ada, tampil sama; HR tidak dapat membedakannya.
 */
export const TEKS_RINGKASAN_TIDAK_TERSEDIA = "Ringkasan tidak tersedia";

/**
 * Pengganti nama peserta yang datanya sudah dihapus atau dianonimkan (KEPUTUSAN-3106): server tidak mengirim nama dan
 * nomor induknya (`registered: false`), dan baris itu tidak bertaut ke detail.
 */
export const TEKS_PESERTA_TIDAK_TERDAFTAR = "Peserta tidak lagi terdaftar";

/** Kesimpulan kelaikan dari dokter pemeriksa (KEPUTUSAN-1789). Daftar final menunggu konfirmasi konsultan medis (PT-65). */
export const LABEL_KESIMPULAN_HASIL: Readonly<Record<string, string>> = {
  fit: "Fit",
  fit_with_notes: "Fit dengan catatan",
  temporarily_unfit: "Tidak fit sementara",
};

/**
 * Label kesimpulan, tanpa warna atau ikon yang menyiratkan penilaian kesehatan (brief KR-39). Nilai kosong atau tak
 * dikenal tampil sebagai "Ringkasan tidak tersedia", bukan ditebak.
 */
export function labelKesimpulanHasil(kesimpulan: string | null): string {
  return kesimpulan !== null && Object.hasOwn(LABEL_KESIMPULAN_HASIL, kesimpulan)
    ? (LABEL_KESIMPULAN_HASIL[kesimpulan] ?? TEKS_RINGKASAN_TIDAK_TERSEDIA)
    : TEKS_RINGKASAN_TIDAK_TERSEDIA;
}

/** Ringkasan hasil dapat dibuka untuk pesanan Terjadwal atau Selesai (US-1914 AC1). */
export const adaRingkasanHasil = (status: string): boolean => status === "scheduled" || status === "completed";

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
