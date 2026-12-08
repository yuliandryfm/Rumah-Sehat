// Pemeriksaan kontras mockup redesign backoffice (alat desain, bukan test). Memakai fungsi yang sama dengan
// web/packages/ui/scripts/kontras.mjs (bacaWarna, rasioKontras; WCAG 2.2 relative luminance) dan membaca nilai warna
// langsung dari token produksi (web/packages/ui/src/tokens.css) serta blok :root tiap berkas arah, sehingga angka
// tidak bisa menyimpang dari mockup. Jalankan dari akar repo: node docs/design/backoffice-2026-12/kontras.mjs
// Hasil ditulis ke docs/design/backoffice-2026-12/kontras.txt. Teks minimal 4,5:1 (SC 1.4.3, termasuk teks tebal
// kecil; tidak memakai keringanan teks besar), non-teks minimal 3:1 (SC 1.4.11).
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { bacaWarna, rasioKontras } from "../../../web/packages/ui/scripts/kontras.mjs";

const DIR = dirname(fileURLToPath(import.meta.url));
const token = bacaWarna(readFileSync(join(DIR, "../../../web/packages/ui/src/tokens.css"), "utf8"));
function rootArah(arah) {
  const html = readFileSync(join(DIR, arah, `${arah}.html`), "utf8");
  const blok = html.match(/:root\s*{[\s\S]*?}/);
  if (blok === null) throw new Error(`:root tidak ada di ${arah}`);
  return bacaWarna(blok[0]);
}

const T = "teks";
const N = "non-teks";
// [id, keterangan, fg, bg, jenis]
const PASANGAN = {
  "arah-1": [
    ["A1-01", "teks kepala dan butir aktif putih di kepala", "on-primary", "bo1-kepala", T],
    ["A1-02", "putih di navigasi samping", "on-primary", "bo1-samping", T],
    ["A1-03", "putih di butir navigasi aktif", "on-primary", "bo1-aktif", T],
    ["A1-04", "putih di hover navigasi", "on-primary", "bo1-hover", T],
    ["A1-05", "teks menu di navigasi samping", "bo1-teks", "bo1-samping", T],
    ["A1-06", "teks menu di hover", "bo1-teks", "bo1-hover", T],
    ["A1-07", "teks redup (email, jam, catatan) di kepala dan halaman masuk", "bo1-redup", "bo1-kepala", T],
    ["A1-08", "teks redup di navigasi samping dan garis kisi halaman masuk", "bo1-redup", "bo1-samping", T],
    ["A1-09", "teks menu tebal di kepala (halaman masuk, kalimat bawah)", "bo1-teks", "bo1-kepala", T],
    ["A1-10", "label BACK OFFICE, angka antrean, avatar (teks gelap di amber)", "bo1-kepala", "bo1-amber", T],
    ["A1-11", "garis aksen bawah kepala (non-teks)", "bo1-amber", "bo1-kepala", N],
    ["A1-12", "bilah dan ikon butir aktif amber (non-teks)", "bo1-amber", "bo1-aktif", N],
    ["A1-13", "teks utama di latar isi", "text-primary", "bo1-latar", T],
    ["A1-14", "teks sekunder di latar isi", "text-secondary", "bo1-latar", T],
    ["A1-15", "teks sekunder di panel putih", "text-secondary", "bg-surface", T],
    ["A1-16", "teks utama di baris terpilih", "text-primary", "bo1-pilih", T],
    ["A1-17", "teks sekunder di baris terpilih", "text-secondary", "bo1-pilih", T],
    ["A1-18", "tautan/tombol teks di baris terpilih", "primary-strong", "bo1-pilih", T],
    ["A1-19", "tautan di latar isi", "primary-strong", "bo1-latar", T],
    ["A1-20", "kepala tabel", "bo1-teks-tabel", "bo1-kepala-tabel", T],
    ["A1-21", "teks sekunder di kepala tabel (judul daftar ringkas)", "text-secondary", "bo1-kepala-tabel", T],
    ["A1-22", "bilah kiri butir terpilih teal (non-teks)", "primary", "bo1-pilih", N],
    ["A1-23", "angka peringatan di ringkasan putih", "warning", "bg-surface", T],
  ],
  "arah-2": [
    ["A2-01", "BACK OFFICE putih di pita sistem", "on-primary", "bo2-pita", T],
    ["A2-02", "teks redup di pita sistem (jam, keterangan)", "bo2-pita-redup", "bo2-pita", T],
    ["A2-03", "angka antrean putih di pil gelap", "on-primary", "bo2-pita", T],
    ["A2-04", "teks utama di latar isi dan halaman masuk", "text-primary", "bo2-latar", T],
    ["A2-05", "teks sekunder di latar isi dan halaman masuk", "text-secondary", "bo2-latar", T],
    ["A2-06", "teks sekunder di panel putih", "text-secondary", "bg-surface", T],
    ["A2-07", "teks butir navigasi aktif", "text-primary", "bo2-aktif", T],
    ["A2-08", "ikon butir aktif (non-teks)", "primary-strong", "bo2-aktif", N],
    ["A2-09", "bilah kiri butir aktif (non-teks)", "primary", "bo2-aktif", N],
    ["A2-10", "teks di hover navigasi dan baris", "text-primary", "bo2-hover", T],
    ["A2-11", "teks sekunder di hover baris", "text-secondary", "bo2-hover", T],
    ["A2-12", "kepala tabel", "bo2-teks-tabel", "bo2-kepala-tabel", T],
    ["A2-13", "teks utama di baris terpilih", "text-primary", "bo2-pilih", T],
    ["A2-14", "teks sekunder di baris terpilih", "text-secondary", "bo2-pilih", T],
    ["A2-15", "segmen aktif (teks teal di putih)", "primary-strong", "bg-surface", T],
    ["A2-16", "segmen tidak aktif di latar segmen", "text-primary", "bo2-latar", T],
    ["A2-17", "chip peran Verifikator", "kp-biru", "kp-biru-bg", T],
    ["A2-18", "chip peran Keuangan", "kp-amber", "kp-amber-bg", T],
    ["A2-19", "angka peringatan di kartu ringkasan", "warning", "bg-surface", T],
    ["A2-20", "teks putih di pita kartu masuk", "on-primary", "bo2-pita", T],
    ["A2-21", "teks redup di pita kartu masuk", "bo2-pita-redup", "bo2-pita", T],
  ],
  "arah-3": [
    ["A3-01", "teks putih (nama merek, butir aktif) di navigasi grafit", "on-primary", "bo3-ink", T],
    ["A3-02", "nama merek putih di atas pendar ungu navigasi", "on-primary", "bo3-glow-min", T],
    ["A3-03", "teks menu di navigasi", "bo3-teks", "bo3-ink", T],
    ["A3-04", "teks menu di hover, tombol perintah, alat penampil foto", "bo3-teks", "bo3-ink-3", T],
    ["A3-05", "teks butir aktif", "on-primary", "bo3-ink-2", T],
    ["A3-06", "teks redup (judul seksi, Akun staf, kaki penampil foto)", "bo3-redup", "bo3-ink", T],
    ["A3-07", "teks redup di tombol perintah", "bo3-redup", "bo3-ink-3", T],
    ["A3-08", "teks redup di atas pendar ungu navigasi", "bo3-redup", "bo3-glow-min", T],
    ["A3-09", "label BACK OFFICE ungu di atas pendar navigasi", "bo3-violet", "bo3-glow-min", T],
    ["A3-10", "chip peran ungu di kartu akun", "bo3-violet", "bo3-chip-min", T],
    ["A3-11", "angka antrean gelap di pil ungu (butir aktif)", "bo3-ink", "bo3-violet", T],
    ["A3-12", "bilah butir aktif ungu (non-teks)", "bo3-violet", "bo3-ink-2", N],
    ["A3-13", "teks putih di hero/halaman masuk, titik pendar terpekat", "on-primary", "bo3-hero-min", T],
    ["A3-14", "teks sekunder hero di titik pendar terpekat", "bo3-hero-redup", "bo3-hero-min", T],
    ["A3-15", "angka putih di ubin kaca hero (komposit terburuk)", "on-primary", "bo3-kaca-hero", T],
    ["A3-16", "teks sekunder di ubin kaca hero", "bo3-hero-redup", "bo3-kaca-hero", T],
    ["A3-17", "ikon ungu di ubin kaca hero (non-teks)", "bo3-violet", "bo3-kaca-hero", N],
    ["A3-18", "titik langsung cyan di hero (non-teks)", "bo3-cyan", "bo3-hero-min", N],
    ["A3-19", "teks utama di kanvas isi", "text-primary", "bo3-kanvas", T],
    ["A3-20", "teks sekunder di kanvas isi", "text-secondary", "bo3-kanvas", T],
    ["A3-21", "tautan di kanvas isi", "primary-strong", "bo3-kanvas", T],
    ["A3-22", "kepala tabel", "bo3-teks-tabel", "bo3-kepala-tabel", T],
    ["A3-23", "segmen tidak aktif di latar segmen", "text-primary", "bo3-kepala-tabel", T],
    ["A3-24", "angka segmen tidak aktif", "text-secondary", "bo3-kepala-tabel", T],
    ["A3-25", "angka segmen aktif ungu di putih", "bo3-violet-tua", "bg-surface", T],
    ["A3-26", "teks utama di baris terpilih", "text-primary", "bo3-pilih", T],
    ["A3-27", "teks sekunder di baris terpilih", "text-secondary", "bo3-pilih", T],
    ["A3-28", "bilah kiri baris terpilih (non-teks)", "bo3-violet-tua", "bo3-pilih", N],
    ["A3-29", "teks sekunder di hover baris dan bilah keputusan", "text-secondary", "bo3-hover", T],
    ["A3-30", "chip KK dan ikon kartu ungu", "bo3-violet-tua", "bo3-violet-bg", T],
    ["A3-31", "batang umur ungu di jalurnya (non-teks)", "bo3-violet-tua", "bo3-garis-terang", N],
    ["A3-32", "ujung batang umur jingga di jalurnya (non-teks)", "bo3-usang", "bo3-garis-terang", N],
    ["A3-33", "batang alokasi teal di jalurnya (non-teks)", "primary", "bo3-garis-terang", N],
    ["A3-34", "ikon Pemulihan akses HR (palet kategori)", "kp-amber", "kp-amber-bg", T],
    ["A3-35", "titik langsung hijau di pil putih (non-teks)", "success", "bg-surface", N],
  ],
  "arah-4": [
    ["A4-01", "teks putih di pita, titik gradien paling terang", "on-primary", "bo4-pita-min", T],
    ["A4-02", "teks sekunder di pita, titik paling terang", "bo4-redup", "bo4-pita-min", T],
    ["A4-03", "teks putih di tab aktif dan ubin kaca", "on-primary", "bo4-kaca", T],
    ["A4-04", "teks sekunder di ubin kaca", "bo4-redup", "bo4-kaca", T],
    ["A4-05", "label BACK OFFICE, angka tab aktif, avatar (gelap di langit)", "bo4-pita", "bo4-langit", T],
    ["A4-06", "garis tab aktif dan titik langsung (non-teks)", "bo4-langit", "bo4-pita-min", N],
    ["A4-07", "ikon langit di ubin kaca (non-teks)", "bo4-langit", "bo4-kaca", N],
    ["A4-08", "teks utama di kanvas", "text-primary", "bo4-kanvas", T],
    ["A4-09", "teks sekunder di kanvas dan segmen", "text-secondary", "bo4-kanvas", T],
    ["A4-10", "tautan Ganti di kotak akun halaman masuk", "primary-strong", "bo4-kanvas", T],
    ["A4-11", "kepala tabel", "bo4-teks-tabel", "bo4-kepala-tabel", T],
    ["A4-12", "teks utama di baris terpilih", "text-primary", "bo4-pilih", T],
    ["A4-13", "teks sekunder di baris terpilih", "text-secondary", "bo4-pilih", T],
    ["A4-14", "bilah kiri baris terpilih (non-teks)", "bo4-kobalt", "bo4-pilih", N],
    ["A4-15", "teks sekunder di hover baris", "text-secondary", "bo4-hover", T],
    ["A4-16", "chip KK, strip kartu masuk, ikon kartu antrean", "bo4-kobalt", "bo4-kobalt-bg", T],
    ["A4-17", "angka segmen aktif kobalt di putih", "bo4-kobalt", "bg-surface", T],
    ["A4-18", "angka langkah putih di lingkaran kobalt", "on-primary", "bo4-kobalt", T],
    ["A4-19", "cincin umur kobalt di jalurnya (non-teks)", "bo4-kobalt", "bo4-cincin", N],
    ["A4-20", "batang alokasi teal di jalurnya (non-teks)", "primary", "bo4-cincin", N],
    ["A4-21", "ikon Pemulihan akses HR (palet kategori)", "kp-amber", "kp-amber-bg", T],
  ],
  bersama: [
    ["S-01", "teks putih di tombol utama", "on-primary", "primary", T],
    ["S-02", "teks putih di segmen aktif (arah 1)", "on-primary", "primary-strong", T],
    ["S-03", "teks utama di putih", "text-primary", "bg-surface", T],
    ["S-04", "tautan dan tombol sekunder di putih", "primary-strong", "bg-surface", T],
    ["S-05", "tombol Tolak (merah di putih)", "danger", "bg-surface", T],
    ["S-06", "badge peringatan", "warning", "warning-bg", T],
    ["S-07", "badge sukses", "success", "mint", T],
    ["S-08", "badge bahaya", "danger", "danger-bg", T],
    ["S-09", "badge info", "primary-strong", "mint", T],
    ["S-10", "chip/badge netral", "text-primary", "bg-neutral", T],
    ["S-11", "teks di kotak cek (peringatan)", "text-primary", "warning-bg", T],
    ["S-12", "batas isian (non-teks)", "border-control", "bg-surface", N],
  ],
};

const baris = [];
let gagal = 0;
for (const [kelompok, daftar] of Object.entries(PASANGAN)) {
  const warna = kelompok === "bersama" ? token : new Map([...token, ...rootArah(kelompok)]);
  baris.push(`# ${kelompok}`);
  for (const [id, ket, fg, bg, jenis] of daftar) {
    const a = warna.get(fg);
    const b = warna.get(bg);
    if (a === undefined || b === undefined) throw new Error(`${id}: warna --c-${a === undefined ? fg : bg} tidak ada`);
    const r = rasioKontras(a, b);
    const min = jenis === T ? 4.5 : 3;
    const lulus = r >= min;
    if (!lulus) gagal += 1;
    baris.push(`${lulus ? "LULUS" : "GAGAL"} ${r.toFixed(2).padStart(6)}:1 (min ${min})  ${id} ${ket}  ${a} / ${b}`);
  }
  baris.push("");
}
const total = Object.values(PASANGAN).reduce((n, d) => n + d.length, 0);
baris.push(`${total} pasangan, ${gagal} gagal`);
writeFileSync(join(DIR, "kontras.txt"), `${baris.join("\n")}\n`);
console.log(baris.slice(-1)[0]);
process.exit(gagal === 0 ? 0 : 1);
