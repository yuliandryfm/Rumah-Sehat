import type { BackofficeComponents } from "@rs/api-client";
import { formatWib } from "../verifikasi/model.ts";

/**
 * Model layar backoffice pemulihan akses HR (A32-T15 P8a, P8b, P9; ADR-032 butir 7.3; rancangan A32-T15 §3.4).
 * Semua yang ada di sini hanya kemudahan tampilan: status, peran, dan pemisahan tugas tetap ditegakkan API Rust
 * (ADR-012), dan setiap kode galat tetap ditangani (K-14).
 */

type S = BackofficeComponents["schemas"];
export type ItemPemulihan = S["RecoveryQueueItemDto"];
export type DetailPemulihan = S["RecoveryDetailDto"];
export type StatusPemulihan = S["RecoveryStatusDto"];
export type VerifikasiTercatat = S["VerificationDto"];
export type JawabanRekan = S["PeerResponseDto"];
export type AlasanTolak = S["RejectReasonDto"];
export type KanalPetugas = S["StaffChannelDto"];
export type AlasanPemulihan = S["StaffReasonDto"];
export type DokumenUrl = S["DocumentUrlDto"];
export type BadanCatat = S["RecordRecoveryRequest"];
export type BadanVerifikasi = S["VerifyRecoveryRequest"];

/** Nama status ADR-032 butir 7.3 "Status" (rancangan §3.4 tabel nada). */
export const LABEL_STATUS: Record<StatusPemulihan, string> = {
  new: "Baru",
  awaiting_verification: "Menunggu verifikasi",
  verified: "Terverifikasi",
  approved: "Disetujui (masa tunggu)",
  executed: "Dieksekusi",
  rejected: "Ditolak",
  cancelled: "Dibatalkan",
  expired: "Kedaluwarsa",
  closed_abuse: "Ditutup (penyalahgunaan)",
};

/** Nada badge K-12 (DG §5.6): simbol dan teks, tidak hanya warna. */
export const NADA_STATUS: Record<StatusPemulihan, "info" | "warning" | "success" | "danger" | "neutral"> = {
  new: "info",
  awaiting_verification: "warning",
  verified: "info",
  approved: "success",
  executed: "success",
  rejected: "danger",
  cancelled: "neutral",
  expired: "neutral",
  closed_abuse: "danger",
};

/** Status terbuka (sama dengan `RecoveryStatus::is_open` di backend). */
export const STATUS_TERBUKA: readonly StatusPemulihan[] = ["new", "awaiting_verification", "verified", "approved"];

export const TEKS_SELIDIKI = "Perlu diselidiki";

/**
 * Kode alasan terakhir yang menandai "Perlu diselidiki" (cermin `INVESTIGATE_REASON_CODES` server, KEPUTUSAN-1044).
 * Dipakai hanya untuk menandai baris yang sudah termuat; tab "Perlu diselidiki" tetap memakai saringan server
 * `investigate=true` (K-10), jadi tidak ada penyaringan di klien.
 */
export const KODE_SELIDIKI: ReadonlySet<string> = new Set(["peer_rejected", "peer_cancelled", "owner_token", "owner_session"]);

export function perluDiselidiki(i: { readonly last_reason_code?: string | null | undefined }): boolean {
  return typeof i.last_reason_code === "string" && KODE_SELIDIKI.has(i.last_reason_code);
}

const LABEL_KANAL: Record<string, string> = {
  public_form: "Formulir publik",
  staff_phone: "Telepon Layanan Pelanggan",
  staff_email: "Email Layanan Pelanggan",
};

export function labelKanal(kode: string): string {
  return LABEL_KANAL[kode] ?? kode;
}

/** Alasan pemulihan (label sama dengan `/bantuan-akses`, rancangan §3.1). */
export const ALASAN_PEMULIHAN: readonly { readonly kode: AlasanPemulihan; readonly label: string }[] = [
  { kode: "lost_number", label: "Nomor WhatsApp hilang" },
  { kode: "changed_number", label: "Ganti nomor WhatsApp" },
  { kode: "other", label: "Lainnya" },
];

export function labelAlasanPemulihan(kode: string): string {
  return ALASAN_PEMULIHAN.find((a) => a.kode === kode)?.label ?? kode;
}

export const KANAL_PETUGAS: readonly { readonly kode: KanalPetugas; readonly label: string }[] = [
  { kode: "staff_phone", label: "Telepon Layanan Pelanggan" },
  { kode: "staff_email", label: "Email Layanan Pelanggan" },
];

/** Label sementara alasan penolakan K-16 (KEPUTUSAN-957), sampai daftar bisnis final (TD-249). */
export const ALASAN_TOLAK: readonly { readonly kode: AlasanTolak; readonly label: string }[] = [
  { kode: "verification_failed", label: "Verifikasi gagal" },
  { kode: "identity_mismatch", label: "Identitas tidak cocok" },
  { kode: "duplicate", label: "Permintaan ganda" },
  { kode: "other", label: "Lainnya" },
];

const LABEL_ALASAN_RIWAYAT: Record<string, string> = {
  peer_rejected: "Ditolak HR rekan",
  peer_cancelled: "Dibatalkan HR rekan",
  owner_token: "Dibatalkan pemilik lewat tautan email",
  owner_session: "Dibatalkan pemilik dari member area",
  staff_cancelled: "Dibatalkan petugas",
  abuse: "Ditutup sebagai penyalahgunaan",
  precondition_failed: "Dibatalkan sistem: prasyarat berubah",
  ...Object.fromEntries(ALASAN_TOLAK.map((a) => [a.kode, a.label])),
};

/** Label kode alasan riwayat (rancangan §3.4); kode lain = "Alasan lain" ditambah kodenya. */
export function labelAlasanRiwayat(kode: string): string {
  return LABEL_ALASAN_RIWAYAT[kode] ?? `Alasan lain (${kode})`;
}

export const LABEL_JAWABAN_REKAN: Record<string, string> = { confirm: "Konfirmasi", reject: "Tolak" };
export const LABEL_JALUR: Record<string, string> = { j1: "J1", j3: "J3" };
export const LABEL_HASIL: Record<string, string> = { confirmed: "Berhasil", failed: "Gagal" };

/** Saringan antrean ke server. */
export interface Saringan {
  readonly status?: StatusPemulihan;
  readonly investigate?: true;
}

export type KunciTab = "new" | "awaiting_verification" | "verified" | "approved" | "selidiki" | "semua";

/** Tab antrean (rancangan §3.4; "Perlu diselidiki" = saringan server K-10). */
export const TAB_ANTREAN: readonly { readonly kunci: KunciTab; readonly label: string; readonly saringan: Saringan }[] = [
  { kunci: "new", label: "Baru", saringan: { status: "new" } },
  { kunci: "awaiting_verification", label: "Menunggu verifikasi", saringan: { status: "awaiting_verification" } },
  { kunci: "verified", label: "Terverifikasi", saringan: { status: "verified" } },
  { kunci: "approved", label: "Disetujui", saringan: { status: "approved" } },
  { kunci: "selidiki", label: TEKS_SELIDIKI, saringan: { investigate: true } },
  { kunci: "semua", label: "Semua", saringan: {} },
];

/**
 * Tab bawaan K-13: Layanan Pelanggan "Baru", Verifikator "Terverifikasi". Akun dengan kedua sub-peran memakai
 * "Baru" (langkah pertama alur); tanpa sub-peran yang dikenal (profil gagal dimuat) memakai "Semua" (KEPUTUSAN-1100).
 */
export function tabBawaan(subPeran: readonly string[]): KunciTab {
  if (subPeran.includes("Layanan Pelanggan")) return "new";
  if (subPeran.includes("Verifikator")) return "verified";
  return "semua";
}

/** Teks tetap layar (rancangan §3.4 dan wireframe C15, verbatim). */
export const TEKS = {
  auditDetail: "Membuka detail ini tercatat di audit log.",
  isianPemohon: "Isian pemohon, belum diverifikasi",
  dimusnahkan: "Data sudah dimusnahkan",
  dicatatOlehAnda: "Dicatat oleh Anda",
  bukanPendaftar:
    "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan. Perusahaan diarahkan ke penunjukan HR baru lewat Verifikator.",
  larangan: "Petugas dilarang meminta atau menerima kode OTP, password, atau kode pemulihan.",
  petunjukCatatan: "Maks. 500 karakter. Jangan tulis kode, password, atau kode pemulihan.",
  diterima: "Diterima. Bila akun memenuhi syarat, permintaan tercatat dan muncul di antrean.",
  fiturMati: "Fitur pemulihan akses belum dinyalakan.",
  emailSendiri: "Email akun HR sama dengan email akun Anda.",
  batasAkun: "Terlalu banyak permintaan dari akun Anda.",
  tanpaAkses: "Akun Anda tidak memiliki akses ke tindakan ini.",
  tidakDitemukan: "Data tidak ditemukan.",
  statusBerubah: "Status permintaan sudah berubah. Muat ulang detail.",
  /** Pesan registry `docs/05-response-codes.md` (rancangan §3.4 tabel kode). */
  pemisahanTugas: "Permintaan ini tidak dapat Anda proses (pemisahan tugas)",
  nomorKantorBaruDiubah: "Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator",
  hanyaPendaftar: "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan",
  konfirmasiRekanDitunggu: "Konfirmasi rekan HR masih ditunggu",
  buktiDuluan: "Buka bukti kewenangan lebih dulu dan nyatakan kecocokan nama.",
} as const;

/** Waktu J3 tersedia (rancangan §3.4 "J3 dapat dicatat mulai {j3_available_at}"). */
export function teksJ3Mulai(waktuWib: string): string {
  return `J3 dapat dicatat mulai ${waktuWib}`;
}

// --- Formulir catat permintaan (Layanan Pelanggan) ------------------------------------------------------------

export interface IsianCatat {
  readonly channel: KanalPetugas | "";
  readonly email: string;
  readonly requester_name: string;
  readonly reason_code: AlasanPemulihan | "";
  readonly note: string;
}
export type NamaIsianCatat = keyof IsianCatat;
export type GalatCatat = Partial<Record<NamaIsianCatat, string>>;

export const ISIAN_CATAT_KOSONG: IsianCatat = { channel: "", email: "", requester_name: "", reason_code: "", note: "" };
export const URUTAN_ISIAN_CATAT: readonly NamaIsianCatat[] = ["channel", "email", "requester_name", "reason_code", "note"];

/** Batas teks bebas server (`NAME_MAX_CHARS` 120, `NOTE_MAX_CHARS` 500 di `recovery_domain.rs`). */
export const BATAS_NAMA = 120;
export const BATAS_CATATAN = 500;
const BATAS_EMAIL = 254;

/** Jumlah karakter seperti server (`chars().count()` Rust = titik kode Unicode), bukan unit UTF-16. */
export function panjangKarakter(teks: string): number {
  return teks.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]/g, "_").length;
}

/** Galat isian formulir catat; objek kosong = boleh dikirim. Validasi sebenarnya tetap di server. */
export function periksaCatat(isian: IsianCatat): GalatCatat {
  const galat: GalatCatat = {};
  if (isian.channel === "") galat.channel = "Pilih kanal.";
  const email = isian.email.trim();
  if (email === "") galat.email = "Email akun HR wajib diisi.";
  else if (panjangKarakter(email) > BATAS_EMAIL) galat.email = "Email akun HR paling banyak 254 karakter.";
  else if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) galat.email = "Format email tidak sesuai. Contoh: nama@perusahaan.co.id.";
  const nama = isian.requester_name.trim();
  if (nama === "") galat.requester_name = "Nama penelepon atau pengirim wajib diisi.";
  else if (panjangKarakter(nama) > BATAS_NAMA) galat.requester_name = "Nama penelepon atau pengirim paling banyak 120 karakter.";
  if (isian.reason_code === "") galat.reason_code = "Pilih alasan.";
  if (panjangKarakter(isian.note.trim()) > BATAS_CATATAN) galat.note = "Catatan paling banyak 500 karakter.";
  return galat;
}

/** Badan permintaan: tepat lima kunci kontrak (`additionalProperties: false`), di-trim, catatan kosong = `null`. */
export function badanCatat(isian: IsianCatat): BadanCatat {
  if (isian.channel === "" || isian.reason_code === "") throw new Error("isian_belum_lengkap");
  const note = isian.note.trim();
  return {
    channel: isian.channel,
    email: isian.email.trim(),
    requester_name: isian.requester_name.trim(),
    reason_code: isian.reason_code,
    note: note === "" ? null : note,
  };
}

// --- Verifikasi (Layanan Pelanggan, P8b) -----------------------------------------------------------------------

/** Jawaban rekan berjenis Konfirmasi (yang boleh dipakai untuk J1). */
export function jawabanKonfirmasi(d: DetailPemulihan): readonly JawabanRekan[] {
  return d.peer_responses.filter((p) => p.response === "confirm");
}

/** "Catat verifikasi" nonaktif bila permintaan dicatat pemanggil (pemisahan tugas, `3117`). */
export function alasanNonaktifCatatVerifikasi(d: DetailPemulihan): string | null {
  return d.recorded_by_me ? TEKS.pemisahanTugas : null;
}

/** J1 butuh minimal satu jawaban Konfirmasi rekan. */
export function alasanNonaktifJ1(d: DetailPemulihan): string | null {
  return jawabanKonfirmasi(d).length === 0 ? TEKS.konfirmasiRekanDitunggu : null;
}

/**
 * J3 nonaktif bila nomor kantor baru diubah (`3118`), pemohon bukan pendaftar (`3119`), atau sebelum
 * `j3_available_at` (`3120`; server menyamakannya dengan waktu dibuat bila tidak ada HR aktif lain).
 */
export function alasanNonaktifJ3(d: DetailPemulihan, sekarang: number): string | null {
  if (d.office_phone_recently_changed) return TEKS.nomorKantorBaruDiubah;
  if (!d.requester_is_registrant) return TEKS.hanyaPendaftar;
  const mulai = Date.parse(d.j3_available_at);
  if (Number.isNaN(mulai) || sekarang < mulai) return teksJ3Mulai(formatWib(d.j3_available_at));
  return null;
}

export interface IsianVerifikasi {
  readonly jalur: "j1" | "j3" | "";
  readonly peerResponseId: string;
  readonly nomorDitelepon: boolean;
  readonly penerimaMembenarkan: boolean;
  readonly namaPenerima: string;
  readonly hasil: "confirmed" | "failed" | "";
  readonly catatan: string;
}
export type NamaIsianVerifikasi = keyof IsianVerifikasi;
export type GalatVerifikasi = Partial<Record<NamaIsianVerifikasi, string>>;

/** Kotak centang tidak pernah tercentang otomatis (KEPUTUSAN-177). */
export const ISIAN_VERIFIKASI_KOSONG: IsianVerifikasi = {
  jalur: "",
  peerResponseId: "",
  nomorDitelepon: false,
  penerimaMembenarkan: false,
  namaPenerima: "",
  hasil: "",
  catatan: "",
};

export const URUTAN_ISIAN_VERIFIKASI: readonly NamaIsianVerifikasi[] = [
  "jalur",
  "peerResponseId",
  "nomorDitelepon",
  "penerimaMembenarkan",
  "namaPenerima",
  "hasil",
  "catatan",
];

/** Galat isian verifikasi; aturan kombinasi sama dengan `validate_verification` di backend (server tetap penentu). */
export function periksaVerifikasi(isian: IsianVerifikasi, d: DetailPemulihan, sekarang: number): GalatVerifikasi {
  const galat: GalatVerifikasi = {};
  if (isian.jalur === "") galat.jalur = "Pilih jalur verifikasi.";
  else if (isian.jalur === "j1") {
    const alasan = alasanNonaktifJ1(d);
    if (alasan !== null) galat.jalur = alasan;
    else if (!jawabanKonfirmasi(d).some((p) => p.peer_response_id === isian.peerResponseId)) galat.peerResponseId = "Pilih jawaban rekan.";
  } else {
    const alasan = alasanNonaktifJ3(d, sekarang);
    if (alasan !== null) galat.jalur = alasan;
    const nama = isian.namaPenerima.trim();
    if (panjangKarakter(nama) > BATAS_NAMA) galat.namaPenerima = "Nama penerima telepon paling banyak 120 karakter.";
    if (isian.hasil === "confirmed") {
      if (!isian.nomorDitelepon) galat.nomorDitelepon = "Wajib dicentang untuk hasil Berhasil lewat J3.";
      if (!isian.penerimaMembenarkan) galat.penerimaMembenarkan = "Wajib dicentang untuk hasil Berhasil lewat J3.";
      if (nama === "") galat.namaPenerima = "Nama penerima telepon wajib diisi untuk hasil Berhasil lewat J3.";
    }
  }
  if (isian.hasil === "") galat.hasil = "Pilih hasil verifikasi.";
  if (panjangKarakter(isian.catatan.trim()) > BATAS_CATATAN) galat.catatan = "Catatan paling banyak 500 karakter.";
  return galat;
}

/**
 * Badan `POST .../verifications`: J1 hanya `peer_response_id`, J3 hanya isian telepon balik (CHECK backend
 * menolak campuran dengan `422 invalid_combination`). Catatan dan nama kosong = `null`.
 */
export function badanVerifikasi(isian: IsianVerifikasi): BadanVerifikasi {
  if (isian.jalur === "" || isian.hasil === "") throw new Error("isian_belum_lengkap");
  const catatan = isian.catatan.trim();
  const note = catatan === "" ? null : catatan;
  if (isian.jalur === "j1") return { route: "j1", outcome: isian.hasil, peer_response_id: isian.peerResponseId, note };
  const nama = isian.namaPenerima.trim();
  return {
    route: "j3",
    outcome: isian.hasil,
    office_phone_called: isian.nomorDitelepon,
    requester_confirmed_in_person: isian.penerimaMembenarkan,
    contact_name: nama === "" ? null : nama,
    note,
  };
}

/** Aksi Layanan Pelanggan per status (rancangan §3.4). */
export function aksiLayananPelanggan(status: StatusPemulihan): { readonly ambil: boolean; readonly catatVerifikasi: boolean } {
  return { ambil: status === "new", catatVerifikasi: status === "awaiting_verification" };
}

// --- Aksi Verifikator (P9) -------------------------------------------------------------------------------------

/** Verifikasi yang menjadi dasar status Terverifikasi (`bound`, hasil Berhasil); `null` bila tidak ada. */
export function verifikasiDasar(d: DetailPemulihan): VerifikasiTercatat | null {
  return d.verifications.find((v) => v.bound && v.outcome === "confirmed") ?? null;
}

/** Aksi Verifikator per status (rancangan §3.4; aturan transisi `RecoveryRules` backend). */
export function aksiVerifikator(d: DetailPemulihan): {
  readonly setujui: boolean;
  readonly tolak: boolean;
  readonly tutup: boolean;
  readonly bukti: boolean;
} {
  const terverifikasi = d.status === "verified";
  return {
    setujui: terverifikasi,
    tolak: terverifikasi,
    tutup: d.status === "new" || d.status === "awaiting_verification" || terverifikasi,
    bukti: terverifikasi && verifikasiDasar(d)?.route === "j3",
  };
}

/** Teks wireframe C15-3 untuk "Setujui" J3 yang belum memenuhi K-15. */
export const TEKS_SETUJUI_MENUNGGU_BUKTI = "\"Setujui\" nonaktif sampai bukti kewenangan dibuka di tampilan ini dan kecocokan nama dinyatakan.";

/**
 * Alasan "Setujui" nonaktif (K-14, K-15): verifikasi dasar atau pencatatan permintaan oleh pemanggil (pemisahan
 * tugas, `3117`; kontrak approve: "Anda pemverifikasi, pencatat ..."), atau untuk J3: bukti kewenangan belum dibuka di
 * tampilan ini atau kecocokan nama belum dinyatakan. `null` = aktif. Server tetap penentu (`3117`, `422`).
 */
export function alasanNonaktifSetujui(d: DetailPemulihan, buktiDibuka: boolean, cocok: boolean): string | null {
  const dasar = verifikasiDasar(d);
  if (dasar === null) return TEKS.statusBerubah;
  if (dasar.verified_by_me || d.recorded_by_me) return TEKS.pemisahanTugas;
  if (dasar.route === "j3" && !(buktiDibuka && cocok)) return TEKS_SETUJUI_MENUNGGU_BUKTI;
  return null;
}

/**
 * Alasan "Buka bukti kewenangan" nonaktif: pemanggil pemverifikasi dasar atau pencatat permintaan (pemisahan tugas)
 * tidak dapat menyetujui, jadi tidak perlu membuka berkas identitas/kewenangan (minimisasi akses, ADR-018). `null` =
 * aktif. Penolakan server untuk `proof_url` dicatat sebagai TD-321.
 */
export function alasanNonaktifBukti(d: DetailPemulihan): string | null {
  const dasar = verifikasiDasar(d);
  if (dasar === null) return TEKS.statusBerubah;
  return dasar.verified_by_me || d.recorded_by_me ? TEKS.pemisahanTugas : null;
}

/** "Batalkan" tersedia untuk Layanan Pelanggan dan Verifikator pada status terbuka, termasuk `approved`. */
export function bolehBatalkan(status: StatusPemulihan): boolean {
  return STATUS_TERBUKA.includes(status);
}
