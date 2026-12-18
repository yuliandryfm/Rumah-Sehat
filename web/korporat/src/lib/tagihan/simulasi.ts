/**
 * Bantuan tampilan halaman bayar tiruan (SIMULASI, KEPUTUSAN-1773) per metode: QRIS, virtual account, kartu kredit
 * ([USER] Telegram 2026-12-18). Semua nilai di sini sintetis dan hanya untuk demo; tidak ada yang dikirim ke server.
 *
 * Kode metode mengikuti `payment.payment_method_types` DOKU yang diterima server untuk korporat: `QRIS`, `CREDIT_CARD`,
 * `VIRTUAL_ACCOUNT_<BANK>` (CHECK `ck_b2b_pay_attempt_method`, migrasi `20261216700000_b2b_payment_attempt.sql`).
 */

export type JenisMetode = "qris" | "va" | "kartu" | "lain";

const AWALAN_VA = "VIRTUAL_ACCOUNT_";

export function jenisMetode(kode: string): JenisMetode {
  if (kode === "QRIS") return "qris";
  if (kode === "CREDIT_CARD") return "kartu";
  if (kode.startsWith(AWALAN_VA) && kode.length > AWALAN_VA.length) return "va";
  return "lain";
}

/** Nama bank dari kode metode VA apa adanya (`VIRTUAL_ACCOUNT_BANK_MANDIRI` -> `BANK MANDIRI`), tanpa daftar karangan. */
export function namaBankVa(kode: string): string {
  return kode.slice(AWALAN_VA.length).replaceAll("_", " ");
}

/** Label metode untuk HR. */
export function labelMetode(kode: string): string {
  switch (jenisMetode(kode)) {
    case "qris":
      return "QRIS";
    case "kartu":
      return "Kartu kredit";
    case "va":
      return `Virtual Account ${namaBankVa(kode)}`;
    case "lain":
      return kode;
  }
}

/** Alfabet referensi `KP-YYMMDD-XXXXXX` (sama dengan `referensiBayarSah`). */
const ALFABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/**
 * Nomor VA SIMULASI 16 digit, tetap untuk satu referensi: MMDD referensi + indeks dua digit tiap karakter akhiran. Di
 * production nomor VA dibuat DOKU di halaman Checkout; nomor ini bukan nomor bank sungguhan dan tidak dapat dibayar.
 */
export function nomorVaSimulasi(referensi: string): string {
  const m = /^KP-[0-9]{2}([0-9]{4})-([0-9A-HJKMNP-TV-Z]{6})$/.exec(referensi);
  if (m === null) return "";
  const [, mmdd = "", akhiran = ""] = m;
  let nomor = mmdd;
  for (let i = 0; i < akhiran.length; i++) nomor += String(ALFABET.indexOf(akhiran.charAt(i))).padStart(2, "0");
  return nomor;
}

/** Digit dikelompokkan per empat untuk dibaca (`1210 0719 ...`). */
export function kelompokDigit(digit: string): string {
  return digit.replace(/(\d{4})(?=\d)/g, "$1 ");
}

/** Cek Luhn (mod 10) untuk nomor kartu yang hanya berisi digit. */
export function luhnSah(digit: string): boolean {
  if (!/^\d+$/.test(digit)) return false;
  let jumlah = 0;
  for (let i = 0; i < digit.length; i++) {
    let d = Number(digit[digit.length - 1 - i]);
    if (i % 2 === 1) {
      d *= 2;
      if (d > 9) d -= 9;
    }
    jumlah += d;
  }
  return jumlah % 10 === 0;
}

/** Isian nomor kartu saat diketik: hanya digit (maks 19), dikelompokkan per empat. */
export function rapikanNomorKartu(isian: string): string {
  return kelompokDigit(isian.replace(/\D/g, "").slice(0, 19));
}

/** Isian masa berlaku saat diketik: `BB/TT`. */
export function rapikanMasaBerlaku(isian: string): string {
  const d = isian.replace(/\D/g, "").slice(0, 4);
  return d.length > 2 ? `${d.slice(0, 2)}/${d.slice(2)}` : d;
}

export interface IsianKartu {
  readonly nomor: string;
  readonly nama: string;
  readonly masaBerlaku: string;
  readonly cvv: string;
}

export type GalatKartu = Partial<Record<keyof IsianKartu, string>>;

/** Kartu American Express (awalan 34/37) memakai kode keamanan 4 digit; kartu lain 3 digit. */
const panjangCvv = (nomor: string): number => (/^3[47]/.test(nomor) ? 4 : 3);

/**
 * Validasi format kartu SIMULASI di peramban (bukan otorisasi): Luhn dan panjang 13-19 digit, nama terisi, masa berlaku
 * `BB/TT` belum lewat (bulan `sekarang` masih berlaku, waktu WIB), CVV 3 digit (4 untuk awalan 34/37).
 */
export function periksaKartu(isian: IsianKartu, sekarang: Date): GalatKartu {
  const galat: GalatKartu = {};
  const nomor = isian.nomor.replace(/\s/g, "");
  if (nomor.length === 0) galat.nomor = "Isi nomor kartu.";
  else if (!/^\d{13,19}$/.test(nomor) || !luhnSah(nomor)) galat.nomor = "Nomor kartu tidak valid. Periksa kembali 13-19 digit nomornya.";
  if (isian.nama.trim().length === 0) galat.nama = "Isi nama seperti tertulis di kartu.";
  const m = /^(\d{2})\/(\d{2})$/.exec(isian.masaBerlaku);
  const bulan = m === null ? 0 : Number(m[1]);
  if (m === null || bulan < 1 || bulan > 12) galat.masaBerlaku = "Isi masa berlaku dengan format BB/TT, misalnya 12/30.";
  else {
    const wib = new Date(sekarang.getTime() + 7 * 3_600_000);
    const kini = wib.getUTCFullYear() * 12 + wib.getUTCMonth();
    if ((2000 + Number(m[2])) * 12 + (bulan - 1) < kini) galat.masaBerlaku = "Kartu sudah kedaluwarsa. Periksa masa berlakunya.";
  }
  if (!new RegExp(`^\\d{${String(panjangCvv(nomor))}}$`).test(isian.cvv)) galat.cvv = `Isi CVV ${String(panjangCvv(nomor))} digit di kartu.`;
  return galat;
}
