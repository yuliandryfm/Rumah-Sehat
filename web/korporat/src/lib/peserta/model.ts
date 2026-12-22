import type { DetailPeserta, IsianTambahPeserta, IsianUbahPeserta } from "./klien.ts";

/** Rute menu Peserta (CR-051 §6.3). */
export const RUTE_DAFTAR_PESERTA = "/peserta";
export const RUTE_TAMBAH_PESERTA = "/peserta/tambah";
/** Impor peserta dari berkas CSV (CR-051 P5, US-1907). */
export const RUTE_IMPOR_PESERTA = "/peserta/impor";
/** Daftar peserta dengan pemberitahuan "peserta dihapus" setelah hapus dari detail (tanpa data peserta di URL). */
export const RUTE_SESUDAH_HAPUS = "/peserta?dihapus=1";

/** Rute detail peserta; ID di-encode supaya tidak pernah membentuk jalur lain. */
export const rutePeserta = (id: string): string => `${RUTE_DAFTAR_PESERTA}/${encodeURIComponent(id)}`;

/** Batas teks pencarian (KEPUTUSAN-1452, server: paling banyak 100 karakter). */
export const PANJANG_CARI_MAKS = 100;
/** Batas nama (US-105 AC1a), nomor induk karyawan (KEPUTUSAN-1429), alasan hapus (KEPUTUSAN-1453). */
export const PANJANG_NAMA_MAKS = 100;
export const PANJANG_NOMOR_INDUK_MAKS = 50;
export const PANJANG_ALASAN_MAKS = 500;

/**
 * Pesan galat isian. Teksnya sama dengan pesan server untuk aturan yang sama (`apps/rs-backend/src/modules/corporate/
 * participant/domain.rs`), tidak pernah menggemakan isi (US-1918 AC4). Pemeriksaan di layar hanya untuk aturan yang
 * pasti (wajib isi, panjang, karakter nomor induk karyawan, tanggal kalender yang sah, tidak di masa depan, tidak lebih
 * dari 120 tahun, dan berusia 18 tahun atau lebih menurut tanggal WIB; KEPUTUSAN-1786); format email dan nomor HP diputuskan server lalu ditampilkan per isian dari
 * `errors[]`. Server tetap penentu akhir untuk semua aturan.
 */
export const PESAN_ISIAN = {
  namaWajib: "Nama wajib diisi",
  namaPanjang: "Nama paling banyak 100 karakter",
  kontakWajib: "Isi email atau nomor HP",
  tanggalLahirWajib: "Tanggal lahir wajib diisi",
  tanggalLahirTidakSah: "Tanggal lahir tidak sah. Periksa tanggal, bulan, dan tahun (4 angka).",
  tanggalLahirMasaDepan: "Tanggal lahir tidak boleh di masa depan",
  tanggalLahirTerlaluLama: "Tanggal lahir tidak boleh lebih dari 120 tahun lalu",
  tanggalLahirDiBawahUmur: "Peserta di bawah 18 tahun belum dapat ditambahkan",
  nomorIndukPanjang: "Nomor induk karyawan paling banyak 50 karakter",
  nomorIndukFormat:
    "Nomor induk karyawan hanya boleh berisi huruf, angka, tanda hubung, titik, garis miring, dan garis bawah",
  alasanWajib: "Alasan hapus wajib diisi",
  alasanPanjang: "Alasan hapus paling banyak 500 karakter tanpa karakter kontrol",
} as const;

/**
 * Isian formulir peserta di layar (semua teks, belum dipangkas). Tanggal lahir diisi sebagai tiga bagian (hari, bulan
 * 1-12, tahun) lalu digabung menjadi `YYYY-MM-DD` saat dikirim (KEPUTUSAN-1487): tampilan tidak bergantung pada
 * lokal peramban.
 */
export interface IsianFormPeserta {
  readonly full_name: string;
  readonly email: string;
  readonly phone: string;
  readonly birth_day: string;
  readonly birth_month: string;
  readonly birth_year: string;
  readonly employee_number: string;
}

export const ISIAN_KOSONG: IsianFormPeserta = {
  full_name: "",
  email: "",
  phone: "",
  birth_day: "",
  birth_month: "",
  birth_year: "",
  employee_number: "",
};

/** Nama isian yang bisa diubah di layar. */
export type NamaIsian = keyof IsianFormPeserta;

/**
 * Kunci galat, urut tampil: nama isian API (`errors[].field`) ditambah `kontak` (email dan nomor HP sama-sama kosong,
 * server: `contact`) yang ditandai pada kedua isian.
 */
export const URUTAN_GALAT = ["full_name", "kontak", "email", "phone", "birth_date", "employee_number"] as const;
export type KunciGalat = (typeof URUTAN_GALAT)[number];
export type GalatIsian = Partial<Record<KunciGalat, string>>;

/** Nama bulan untuk pilihan tanggal lahir (indeks 0 = Januari). */
export const NAMA_BULAN = [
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

const BATAS_UMUR_TAHUN = 120;
/** Usia minimum peserta (US-1907 AC13 = US-1918 AC4, `[USER]` KEPUTUSAN-1783, KEPUTUSAN-1786); tepat 18 tahun diterima. */
const USIA_MINIMUM_TAHUN = 18;

/** Tanggal yang sama `tahun` tahun sebelum `hariIni` (`YYYY-MM-DD`), sebagai teks untuk dibandingkan leksikal. */
const tahunSebelum = (hariIni: string, tahun: number): string =>
  `${String(Number(hariIni.slice(0, 4)) - tahun).padStart(4, "0")}${hariIni.slice(4)}`;

/** Tanggal hari ini menurut WIB (`YYYY-MM-DD`), sama dengan acuan server (US-105 AC1a). */
export function hariIniWib(sekarang: Date = new Date()): string {
  return new Intl.DateTimeFormat("en-CA", {
    timeZone: "Asia/Jakarta",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).format(sekarang);
}

/**
 * Gabungkan tiga bagian tanggal lahir menjadi `YYYY-MM-DD`. `null` bila belum lengkap atau bukan tanggal kalender
 * yang sah (mis. 31 April, 29 Februari di tahun bukan kabisat).
 */
export function gabungTanggal(hari: string, bulan: string, tahun: string): string | null {
  const h = hari.trim();
  const b = bulan.trim();
  const t = tahun.trim();
  if (!/^\d{1,2}$/.test(h) || !/^\d{1,2}$/.test(b) || !/^\d{4}$/.test(t)) return null;
  const [nh, nb, nt] = [Number(h), Number(b), Number(t)];
  if (nb < 1 || nb > 12 || nh < 1 || nt < 1) return null;
  const hariDalamBulan = new Date(Date.UTC(nt, nb, 0)).getUTCDate();
  if (nh > hariDalamBulan) return null;
  return `${t}-${String(nb).padStart(2, "0")}-${String(nh).padStart(2, "0")}`;
}

/** Pecah `YYYY-MM-DD` dari server menjadi tiga bagian isian (bulan tanpa nol di depan, sesuai nilai pilihan). */
export function pecahTanggal(iso: string): Pick<IsianFormPeserta, "birth_day" | "birth_month" | "birth_year"> {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (m === null) return { birth_day: "", birth_month: "", birth_year: "" };
  return { birth_day: String(Number(m[3])), birth_month: String(Number(m[2])), birth_year: m[1] ?? "" };
}

function periksaTanggalLahir(i: IsianFormPeserta, hariIni: string): string | undefined {
  if (i.birth_day.trim() === "" && i.birth_month.trim() === "" && i.birth_year.trim() === "") {
    return PESAN_ISIAN.tanggalLahirWajib;
  }
  const iso = gabungTanggal(i.birth_day, i.birth_month, i.birth_year);
  if (iso === null) return PESAN_ISIAN.tanggalLahirTidakSah;
  if (iso > hariIni) return PESAN_ISIAN.tanggalLahirMasaDepan;
  if (iso < tahunSebelum(hariIni, BATAS_UMUR_TAHUN)) return PESAN_ISIAN.tanggalLahirTerlaluLama;
  // Sama dengan server (`participant-import` `years_before`): 29 Februari menjadi 28 Februari di tahun bukan kabisat.
  // Perbandingan teks memberi hasil yang sama karena "YYYY-02-29" tidak pernah sah di tahun itu.
  if (iso > tahunSebelum(hariIni, USIA_MINIMUM_TAHUN)) return PESAN_ISIAN.tanggalLahirDiBawahUmur;
  return undefined;
}

const panjang = (s: string): number => Array.from(s).length;
const NOMOR_INDUK = /^[A-Za-z0-9._/-]+$/;
// Karakter kontrol C0, DEL, dan C1 (server: `char::is_control`).
// eslint-disable-next-line no-control-regex
const KONTROL = /[\u0000-\u001f\u007f-\u009f]/u;

/** Pemeriksaan di layar sebelum kirim (KU-01). Kosong = boleh dikirim; server tetap memeriksa ulang semuanya. */
export function periksaIsian(i: IsianFormPeserta, hariIni: string = hariIniWib()): GalatIsian {
  const g: GalatIsian = {};
  const nama = i.full_name.trim();
  if (nama === "") g.full_name = PESAN_ISIAN.namaWajib;
  else if (panjang(nama) > PANJANG_NAMA_MAKS) g.full_name = PESAN_ISIAN.namaPanjang;
  if (i.email.trim() === "" && i.phone.trim() === "") g.kontak = PESAN_ISIAN.kontakWajib;
  const tanggal = periksaTanggalLahir(i, hariIni);
  if (tanggal !== undefined) g.birth_date = tanggal;
  const induk = i.employee_number.trim();
  if (induk !== "") {
    if (panjang(induk) > PANJANG_NOMOR_INDUK_MAKS) g.employee_number = PESAN_ISIAN.nomorIndukPanjang;
    else if (!NOMOR_INDUK.test(induk)) g.employee_number = PESAN_ISIAN.nomorIndukFormat;
  }
  return g;
}

/**
 * Galat per isian dari server (`errors[].field`) ke isian formulir. `contact` (email dan nomor HP sama-sama kosong)
 * menjadi galat `kontak` yang menandai kedua isian. Isian lain (mis. `nik`, yang tidak pernah dikirim layar ini)
 * diabaikan; pemanggil tetap menampilkan pesan umum.
 */
export function galatKeIsian(isian: Readonly<Record<string, string>>): GalatIsian {
  const g: GalatIsian = {};
  for (const n of URUTAN_GALAT) {
    const p = n === "kontak" ? isian["contact"] : isian[n];
    if (p !== undefined) g[n] = p;
  }
  return g;
}

const tanggalIso = (i: IsianFormPeserta): string =>
  gabungTanggal(i.birth_day, i.birth_month, i.birth_year) ?? `${i.birth_year.trim()}-${i.birth_month.trim()}-${i.birth_day.trim()}`;

const atauNull = (s: string): string | null => {
  const t = s.trim();
  return t === "" ? null : t;
};

/** Isian `POST /v1/corporate/participants`. NIK tidak pernah dikirim (US-1918 AC6, KEPUTUSAN-1428). */
export function keIsianTambah(id: string, i: IsianFormPeserta, grupIds: readonly string[] = []): IsianTambahPeserta {
  return {
    ...(grupIds.length === 0 ? {} : { group_ids: [...grupIds] }),
    corporate_participant_id: id,
    full_name: i.full_name.trim(),
    email: atauNull(i.email),
    phone: atauNull(i.phone),
    birth_date: tanggalIso(i),
    employee_number: atauNull(i.employee_number),
  };
}

/** Isian `PUT /v1/corporate/participants/{id}`: seluruh data ditambah `version` dari detail (KEPUTUSAN-1450). */
export function keIsianUbah(version: number, i: IsianFormPeserta): IsianUbahPeserta {
  return {
    version,
    full_name: i.full_name.trim(),
    email: atauNull(i.email),
    phone: atauNull(i.phone),
    birth_date: tanggalIso(i),
    employee_number: atauNull(i.employee_number),
  };
}

/** Formulir ubah diisi dari detail. */
export function dariDetail(d: DetailPeserta): IsianFormPeserta {
  return {
    full_name: d.full_name,
    email: d.email ?? "",
    phone: d.phone ?? "",
    ...pecahTanggal(d.birth_date),
    employee_number: d.employee_number ?? "",
  };
}

/** Alasan hapus (KEPUTUSAN-1453): 1-500 karakter setelah dipangkas, tanpa karakter kontrol. `null` = sah. */
export function periksaAlasan(alasan: string): string | null {
  const t = alasan.trim();
  if (t === "") return PESAN_ISIAN.alasanWajib;
  if (panjang(t) > PANJANG_ALASAN_MAKS || KONTROL.test(t)) return PESAN_ISIAN.alasanPanjang;
  return null;
}

/**
 * Nomor HP tersamar dari server (`****7788`, KEPUTUSAN-1422) untuk tampilan: tanda bintang menjadi `•••• ` supaya
 * terbaca sebagai bagian tersembunyi. Hanya tampilan; aturan penyamaran tetap di server.
 */
export function tampilNomorTersamar(tersamar: string): string {
  const m = /^\*+(.*)$/.exec(tersamar);
  return m === null ? tersamar : `•••• ${m[1] ?? ""}`;
}

/**
 * Nomor HP lengkap di detail (server menyimpan bentuk `+62...`): dikelompokkan `+62 812-0000-7788` supaya mudah dibaca
 * dan dicocokkan. Bentuk lain ditampilkan apa adanya.
 */
export function tampilNomorHp(nomor: string): string {
  const m = /^\+62(\d{3})(\d{4})(\d+)$/.exec(nomor);
  if (m === null) return nomor;
  return `+62 ${m[1] ?? ""}-${m[2] ?? ""}-${m[3] ?? ""}`;
}
