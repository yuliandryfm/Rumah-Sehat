/**
 * Model layar impor peserta (CR-051 P5, US-1907; KR-30-KR-32 disesuaikan ke tingkat perusahaan, KEPUTUSAN-1431). Teks
 * dipilih dari kode server (`status`, `field`, `code`), bukan dari isi berkas: baris galat tidak pernah menampilkan isi
 * selnya (AC12), dan isi berkas tidak pernah disimpan di browser (hanya di memori halaman sampai dikonfirmasi).
 */

/** PB-23 (KEPUTUSAN-782): batas berkas yang juga ditegakkan BFF dan API. */
export const UKURAN_BERKAS_MAKS = 2_097_152;
/** PB-23: baris peserta paling banyak per berkas. */
export const BARIS_MAKS = 2_000;
/** Nama berkas templat yang diunduh. */
export const NAMA_TEMPLAT = "templat-peserta-ruang-sehat.csv";
/**
 * Isi templat: BOM UTF-8 (Excel membuka huruf non-ASCII dengan benar), header persis yang dikenali server, dan dua baris
 * contoh sintetis (domain `contoh.co.id`, diawali "Contoh" supaya tidak terimpor tanpa sengaja sebagai karyawan nyata).
 * Dibuat di browser (Blob), tanpa berkas statis dan tanpa panggilan server.
 */
export const TEMPLAT_CSV =
  "\uFEFFnama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan\r\n" +
  "Contoh Budi Santoso,budi.santoso@contoh.co.id,081234567801,1988-03-14,KRY-001\r\n" +
  "Contoh Sari Wulandari,,081234567802,1992-11-02,KRY-002\r\n";

/** Mengunduh templat lewat URL Blob sementara; tidak melakukan apa pun bila browser tidak mendukung. */
export function unduhTemplat(dok: Document = document): void {
  if (typeof URL.createObjectURL !== "function") return;
  const url = URL.createObjectURL(new Blob([TEMPLAT_CSV], { type: "text/csv;charset=utf-8" }));
  const a = dok.createElement("a");
  a.href = url;
  a.download = NAMA_TEMPLAT;
  dok.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 0);
}

/** Kolom berkas yang dikenali, urut templat (KEPUTUSAN-721 usulan, KEPUTUSAN-1429). */
export const KOLOM_BERKAS: readonly { readonly nama: string; readonly wajib: string; readonly ket: string }[] = [
  { nama: "nama", wajib: "Wajib", ket: "Nama lengkap karyawan. Header \"Nama Lengkap\" juga diterima." },
  { nama: "email", wajib: "Email atau nomor HP", ket: "Salah satu dari email atau nomor HP wajib diisi." },
  { nama: "nomor_hp", wajib: "Email atau nomor HP", ket: "Contoh 081234567890 atau +6281234567890. Di Excel, format kolom ini sebagai Teks agar angka 0 di depan tidak hilang." },
  { nama: "tanggal_lahir", wajib: "Wajib", ket: "Format TTTT-BB-HH, contoh 1990-05-17. Di Excel boleh berupa sel tanggal. Peserta harus berusia 18 tahun atau lebih." },
  { nama: "nomor_induk_karyawan", wajib: "Opsional", ket: "Nomor induk dari sistem HR Anda. Bila ada yang diawali 0, format kolom ini sebagai Teks di Excel agar angka 0 di depan tidak hilang." },
];

export type StatusBaris = "new" | "matched" | "invalid" | "duplicate";

export const LABEL_STATUS: Record<StatusBaris, string> = {
  new: "Peserta baru",
  matched: "Sudah terdaftar",
  invalid: "Perlu diperbaiki",
  duplicate: "Ganda",
};

export const NADA_STATUS: Record<StatusBaris, "success" | "info" | "danger" | "warning"> = {
  new: "success",
  matched: "info",
  invalid: "danger",
  duplicate: "warning",
};

const LABEL_FIELD: Record<string, string> = {
  full_name: "Nama",
  email: "Email",
  phone: "Nomor HP",
  contact: "Kontak",
  birth_date: "Tanggal lahir",
  employee_number: "Nomor induk karyawan",
  row: "Baris",
};

const ALASAN: Record<string, string> = {
  required: "wajib diisi",
  invalid_format: "formatnya tidak sesuai",
  too_long: "terlalu panjang",
  control_character: "berisi karakter yang tidak diizinkan",
  in_future: "tidak boleh setelah hari ini",
  too_old: "lebih dari 120 tahun lalu",
  number_precision: "lebih dari 15 digit sehingga Excel mengubah digit terakhirnya. Format kolomnya sebagai Teks, lalu ketik ulang",
  column_count: "jumlah kolomnya tidak sama dengan header",
  matches_multiple: "email, nomor HP, dan nomor induknya menunjuk peserta tersimpan yang berbeda",
};

/** Satu galat baris dari server menjadi kalimat tanpa isi sel. */
export function teksGalatBaris(field: string, code: string, barisPertama: number | null | undefined): string {
  if (field === "contact" && code === "required") return "Email atau nomor HP wajib diisi salah satu";
  if (field === "row" && code === "column_count") return "Jumlah kolom tidak sama dengan header";
  if (field === "birth_date" && code === "underage") return "Peserta di bawah 18 tahun belum dapat diimpor";
  if (field === "phone" && code === "number_cell") {
    return "Nomor HP terbaca sebagai angka di Excel sehingga 0 atau + di depannya hilang. Format kolom nomor_hp sebagai Teks, lalu ketik ulang";
  }
  if (field === "birth_date" && code === "number_cell") {
    return "Tanggal lahir terbaca sebagai angka di Excel. Format kolom tanggal_lahir sebagai Tanggal, atau ketik TTTT-BB-HH";
  }
  if (field === "row" && code === "matches_multiple") return `Email, nomor HP, dan nomor induknya menunjuk peserta tersimpan yang berbeda`;
  const label = LABEL_FIELD[field] ?? "Isian";
  if (code === "duplicate") {
    return barisPertama === null || barisPertama === undefined
      ? `${label} sama dengan baris lain`
      : `${label} sama dengan baris ${String(barisPertama)}`;
  }
  return `${label} ${ALASAN[code] ?? "tidak valid"}`;
}

const LABEL_BEDA: Record<string, string> = {
  full_name: "nama",
  email: "email",
  phone: "nomor HP",
  birth_date: "tanggal lahir",
  employee_number: "nomor induk",
};

/** Baris `matched` dengan data berkas yang berbeda: data tersimpan tidak diubah (KEPUTUSAN-1433). */
export function teksBeda(fields: readonly string[]): string | null {
  if (fields.length === 0) return null;
  const nama = fields.map((f) => LABEL_BEDA[f] ?? f);
  return `Berbeda dari data tersimpan (${nama.join(", ")}); data tersimpan tidak diubah`;
}

/** Jenis media XLSX yang dikirim ke API (jenis sebenarnya tetap diperiksa server dari isi berkas). */
export const JENIS_XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/** Pemeriksaan berkas di browser sebelum dikirim (bukan kontrol keamanan: server memeriksa ulang dari isi). */
export function periksaBerkas(berkas: { readonly name: string; readonly size: number }): string | null {
  const nama = berkas.name.toLowerCase();
  if (nama.endsWith(".xls")) {
    return "Format Excel lama (.xls) tidak didukung. Di Excel, pilih Simpan Sebagai lalu \"Buku Kerja Excel (.xlsx)\".";
  }
  if (nama.endsWith(".xlsm") || nama.endsWith(".xlsb")) {
    return "Berkas Excel bermakro atau biner tidak didukung. Di Excel, pilih Simpan Sebagai lalu \"Buku Kerja Excel (.xlsx)\".";
  }
  if (!nama.endsWith(".csv") && !nama.endsWith(".xlsx")) return "Pilih berkas berakhiran .xlsx atau .csv.";
  if (berkas.size === 0) return "Berkas kosong. Isi data peserta di templat lalu pilih lagi.";
  if (berkas.size > UKURAN_BERKAS_MAKS) return "Berkas lebih dari 2 MB. Bagi menjadi beberapa berkas berisi paling banyak 2.000 peserta.";
  return null;
}

/** Ukuran berkas yang ramah dibaca ("12,4 KB"). */
export function teksUkuran(byte: number): string {
  if (byte < 1024) return `${String(byte)} byte`;
  const kb = byte / 1024;
  if (kb < 1024) return `${kb.toLocaleString("id-ID", { maximumFractionDigits: 1 })} KB`;
  return `${(kb / 1024).toLocaleString("id-ID", { maximumFractionDigits: 1 })} MB`;
}

export function angka(n: number): string {
  return n.toLocaleString("id-ID");
}
