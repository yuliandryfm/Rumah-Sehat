/**
 * Ilustrasi dekoratif kepala hero arah visual B "Hangat modern" (pilihan owner 2026-12-07). Bentuk dan warna disalin
 * dari mockup yang dipilih `docs/design/korporat-2026-12/arah-B/arah-B.html` (hero Beranda, hero Peserta, seni kartu
 * layanan). Warna di sini adalah warna aset gambar (pola `WARNA_LOGO` di @rs/ui), bukan token teks: tidak ada teks di
 * atasnya. Selalu `aria-hidden` dan tidak dapat difokus; disembunyikan di layar sempit lewat CSS (`.kp-ilustrasi`).
 * Satu ilustrasi per halaman, sehingga id gradien tetap tidak bentrok.
 */
export const WARNA_ILUSTRASI = {
  teal: "#087f78",
  tealTua: "#065f59",
  tealBayang: "#0b6f69",
  mint: "#dff4ed",
  mintLembut: "#c9ecdf",
  daun: "#2aa188",
  garis: "#cfe1dc",
  garisMuda: "#e4ece9",
  putih: "#ffffff",
  putihMint: "#f3faf7",
  peach: "#ffe3cc",
  jingga: "#f6a96b",
  koral: "#ef7d62",
  abu: "#5c6b6f",
  kulit1: "#f6c9a6",
  kulit2: "#e9b38c",
  kulit3: "#f2c4a0",
  rambut1: "#3b2a20",
  rambut2: "#1f1a17",
  rambut3: "#5a3b2a",
} as const;

export type JenisIlustrasi = "beranda" | "peserta" | "pesanan" | "tagihan" | "verifikasi";

const W = WARNA_ILUSTRASI;

function Beranda() {
  return (
    <svg className="kp-ilustrasi kp-ilustrasi--besar" viewBox="0 0 380 220" aria-hidden="true" focusable="false">
      <defs>
        <linearGradient id="kp-ilus-hati" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor={W.jingga} />
          <stop offset="1" stopColor={W.koral} />
        </linearGradient>
        <linearGradient id="kp-ilus-papan" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={W.putih} />
          <stop offset="1" stopColor={W.putihMint} />
        </linearGradient>
      </defs>
      <circle cx="250" cy="118" r="96" fill={W.peach} />
      <circle cx="330" cy="46" r="34" fill={W.mintLembut} />
      <circle cx="92" cy="190" r="22" fill={W.mintLembut} />
      <rect x="186" y="44" width="136" height="164" rx="18" fill={W.tealBayang} opacity=".12" transform="translate(6 8)" />
      <rect x="186" y="44" width="136" height="164" rx="18" fill="url(#kp-ilus-papan)" />
      <rect x="226" y="32" width="56" height="24" rx="10" fill={W.teal} />
      <circle cx="254" cy="44" r="4" fill={W.mint} />
      {[88, 128].map((y, i) => (
        <g key={y}>
          <circle cx="214" cy={y} r="11" fill={W.daun} />
          <path d={`m209 ${String(y)} 4 4 7-8`} stroke={W.putih} strokeWidth="2.6" fill="none" strokeLinecap="round" strokeLinejoin="round" />
          <rect x="234" y={y - 8} width={i === 0 ? 68 : 60} height="8" rx="4" fill={W.garis} />
          <rect x="234" y={y + 5} width={i === 0 ? 44 : 50} height="6" rx="3" fill={W.garisMuda} />
        </g>
      ))}
      <circle cx="214" cy="168" r="11" fill="none" stroke={W.daun} strokeWidth="2.5" strokeDasharray="4 3" />
      <rect x="234" y="160" width="64" height="8" rx="4" fill={W.garis} />
      <rect x="234" y="173" width="36" height="6" rx="3" fill={W.garisMuda} />
      <g transform="translate(120 128) scale(1.9)">
        <path d="M0 18C-30-2-32-26-14-32C-5-35 0-28 0-22C0-28 5-35 14-32C32-26 30-2 0 18Z" fill="url(#kp-ilus-hati)" />
        <path d="M-24-12h10l4-8 6 16 4-10 3 2h17" stroke={W.putih} strokeWidth="2.2" fill="none" strokeLinecap="round" strokeLinejoin="round" />
      </g>
      <g transform="translate(30 30)">
        <rect width="74" height="66" rx="14" fill={W.putih} />
        <rect width="74" height="20" rx="10" fill={W.teal} />
        <rect y="10" width="74" height="10" fill={W.teal} />
        <g fill={W.garis}>
          <circle cx="16" cy="34" r="4" />
          <circle cx="30" cy="34" r="4" />
          <circle cx="44" cy="34" r="4" />
          <circle cx="58" cy="34" r="4" />
          <circle cx="16" cy="50" r="4" />
          <circle cx="30" cy="50" r="4" />
          <circle cx="58" cy="50" r="4" />
        </g>
        <circle cx="44" cy="50" r="6" fill={W.jingga} />
      </g>
      <g transform="translate(318 150) rotate(-18)">
        <path d="M0 0C-4-26 10-46 34-50C38-24 24-4 0 0Z" fill={W.daun} />
        <path d="M2-2C10-18 20-30 32-46" stroke={W.putih} strokeWidth="2" fill="none" strokeLinecap="round" />
      </g>
      <g transform="translate(340 196) rotate(28)">
        <path d="M0 0C-3-18 7-32 24-35C27-17 17-3 0 0Z" fill={W.teal} />
      </g>
      <g fill={W.jingga}>
        <path d="M160 26h4v-6h4v6h4v4h-4v6h-4v-6h-4z" />
        <path d="M356 104h3v-5h3v5h3v3h-3v5h-3v-5h-3z" />
      </g>
    </svg>
  );
}

function Peserta() {
  return (
    <svg className="kp-ilustrasi" viewBox="0 0 240 120" aria-hidden="true" focusable="false">
      <circle cx="170" cy="66" r="56" fill={W.peach} />
      <circle cx="70" cy="40" r="26" fill={W.mintLembut} />
      <g transform="translate(70 30)">
        <circle cx="0" cy="30" r="16" fill={W.kulit1} />
        <path d="M-30 92c2-24 14-38 30-38s28 14 30 38z" fill={W.daun} />
        <path d="M-16 24c2-14 26-16 32-2-6-4-20-6-32 2z" fill={W.rambut1} />
      </g>
      <g transform="translate(170 22)">
        <circle cx="0" cy="30" r="18" fill={W.kulit2} />
        <path d="M-34 98c2-27 16-42 34-42s32 15 34 42z" fill={W.teal} />
        <path d="M-18 26c0-18 34-20 36 0-8-8-26-8-36 0z" fill={W.rambut2} />
        <path d="M-4 56l4 10 4-10" fill={W.mint} />
      </g>
      <g transform="translate(120 46)">
        <circle cx="0" cy="22" r="14" fill={W.kulit3} />
        <path d="M-26 74c2-20 12-32 26-32s24 12 26 32z" fill={W.jingga} />
        <path d="M-14 22c-2-16 28-18 28 0 0 0-4-10-14-10s-14 10-14 10z" fill={W.rambut3} />
      </g>
      <g transform="translate(212 20) rotate(20)">
        <path d="M0 0C-3-16 6-28 20-30C22-14 14-2 0 0Z" fill={W.daun} />
      </g>
    </svg>
  );
}

/** Seni kartu "Medical check-up" arah B (papan klip + stetoskop), diperbesar untuk hero Pesanan dan Katalog. */
function Pesanan() {
  return (
    <svg className="kp-ilustrasi" viewBox="0 0 240 120" aria-hidden="true" focusable="false">
      <circle cx="168" cy="62" r="54" fill={W.peach} />
      <circle cx="62" cy="34" r="22" fill={W.mintLembut} />
      <g transform="translate(64 6) scale(1.3)">
        <circle cx="70" cy="44" r="32" fill={W.putih} opacity=".6" />
        <rect x="30" y="16" width="44" height="56" rx="8" fill={W.putih} />
        <rect x="42" y="11" width="20" height="10" rx="4" fill={W.teal} />
        <rect x="38" y="30" width="28" height="4" rx="2" fill={W.garis} />
        <rect x="38" y="40" width="22" height="4" rx="2" fill={W.garis} />
        <rect x="38" y="50" width="26" height="4" rx="2" fill={W.garis} />
        <path d="M78 22v14a10 10 0 0 0 20 0V22" stroke={W.teal} strokeWidth="4" fill="none" strokeLinecap="round" />
        <path d="M88 46v8a12 12 0 0 1-24 0" stroke={W.teal} strokeWidth="4" fill="none" strokeLinecap="round" />
        <circle cx="64" cy="58" r="6" fill={W.koral} />
      </g>
      <g transform="translate(214 24) rotate(20)">
        <path d="M0 0C-3-16 6-28 20-30C22-14 14-2 0 0Z" fill={W.daun} />
      </g>
    </svg>
  );
}

/** Lembar invoice bergaya sama (papan putih, garis isi, lingkaran centang daun). */
function Tagihan() {
  return (
    <svg className="kp-ilustrasi" viewBox="0 0 240 120" aria-hidden="true" focusable="false">
      <circle cx="166" cy="64" r="54" fill={W.peach} />
      <circle cx="66" cy="36" r="22" fill={W.mintLembut} />
      <rect x="124" y="16" width="76" height="96" rx="12" fill={W.tealBayang} opacity=".12" transform="translate(5 6)" />
      <rect x="124" y="16" width="76" height="96" rx="12" fill={W.putih} />
      <rect x="136" y="30" width="34" height="7" rx="3.5" fill={W.teal} />
      <rect x="136" y="46" width="52" height="5" rx="2.5" fill={W.garis} />
      <rect x="136" y="57" width="44" height="5" rx="2.5" fill={W.garis} />
      <rect x="136" y="68" width="48" height="5" rx="2.5" fill={W.garisMuda} />
      <rect x="136" y="86" width="26" height="8" rx="4" fill={W.jingga} />
      <circle cx="196" cy="98" r="13" fill={W.daun} />
      <path d="m190 98 4 4 8-8" stroke={W.putih} strokeWidth="2.6" fill="none" strokeLinecap="round" strokeLinejoin="round" />
      <g transform="translate(96 96) rotate(-24)">
        <path d="M0 0C-3-16 6-28 20-30C22-14 14-2 0 0Z" fill={W.teal} />
      </g>
    </svg>
  );
}

/** Seni kartu "Vaksinasi" arah B (perisai + centang) sebagai tanda verifikasi. */
function Verifikasi() {
  return (
    <svg className="kp-ilustrasi" viewBox="0 0 240 120" aria-hidden="true" focusable="false">
      <circle cx="166" cy="62" r="54" fill={W.peach} />
      <circle cx="64" cy="36" r="22" fill={W.mintLembut} />
      <g transform="translate(96 4) scale(1.35)">
        <circle cx="56" cy="42" r="32" fill={W.putih} opacity=".6" />
        <path d="M56 10 30 20v18c0 17 11 29 26 36 15-7 26-19 26-36V20z" fill={W.putih} />
        <path d="m45 42 8 8 15-16" stroke={W.daun} strokeWidth="5" fill="none" strokeLinecap="round" strokeLinejoin="round" />
      </g>
      <g transform="translate(212 26) rotate(20)">
        <path d="M0 0C-3-16 6-28 20-30C22-14 14-2 0 0Z" fill={W.daun} />
      </g>
    </svg>
  );
}

export type JenisSeniLayanan = "mass_mcu" | "mass_vaccination" | "mass_lab";

/**
 * Seni kartu layanan dasbor Beranda (mockup arah B, bagian "Pesan layanan untuk karyawan"): papan periksa +
 * stetoskop (MCU), perisai + jarum suntik (vaksinasi), tabung grafik (lab). Jalur disalin dari mockup; dekoratif.
 */
export function SeniLayanan({ jenis }: { readonly jenis: JenisSeniLayanan }) {
  if (jenis === "mass_mcu") {
    return (
      <svg className="kp-seni-layanan" viewBox="0 0 112 84" aria-hidden="true" focusable="false">
        <circle cx="70" cy="44" r="32" fill={W.putih} opacity=".6" />
        <rect x="30" y="16" width="44" height="56" rx="8" fill={W.putih} />
        <rect x="42" y="11" width="20" height="10" rx="4" fill={W.teal} />
        <rect x="38" y="32" width="28" height="5" rx="2.5" fill={W.garis} />
        <rect x="38" y="43" width="22" height="5" rx="2.5" fill={W.garis} />
        <rect x="38" y="54" width="26" height="5" rx="2.5" fill={W.garis} />
        <path d="M78 22v14a10 10 0 0 0 20 0V22" stroke={W.teal} strokeWidth="4" fill="none" strokeLinecap="round" />
        <path d="M88 46v8a12 12 0 0 1-24 0" stroke={W.teal} strokeWidth="4" fill="none" strokeLinecap="round" />
        <circle cx="64" cy="58" r="6" fill={W.koral} />
      </svg>
    );
  }
  if (jenis === "mass_vaccination") {
    return (
      <svg className="kp-seni-layanan" viewBox="0 0 112 84" aria-hidden="true" focusable="false">
        <circle cx="56" cy="42" r="32" fill={W.putih} opacity=".6" />
        <path d="M56 10 30 20v18c0 17 11 29 26 36 15-7 26-19 26-36V20z" fill={W.putih} />
        <path d="m45 42 8 8 15-16" stroke={W.daun} strokeWidth="5" fill="none" strokeLinecap="round" strokeLinejoin="round" />
        <g transform="translate(84 18) rotate(45)">
          <rect x="-5" y="0" width="10" height="34" rx="3" fill={W.teal} />
          <rect x="-8" y="-4" width="16" height="5" rx="2" fill={W.tealTua} />
          <rect x="-1.2" y="34" width="2.4" height="12" fill={W.abu} />
        </g>
      </svg>
    );
  }
  return (
    <svg className="kp-seni-layanan" viewBox="0 0 112 84" aria-hidden="true" focusable="false">
      <circle cx="56" cy="44" r="32" fill={W.putih} opacity=".6" />
      <rect x="30" y="14" width="14" height="56" rx="7" fill={W.putih} />
      <rect x="30" y="44" width="14" height="26" rx="7" fill={W.koral} />
      <rect x="50" y="20" width="14" height="50" rx="7" fill={W.putih} />
      <rect x="50" y="38" width="14" height="32" rx="7" fill={W.daun} />
      <rect x="70" y="10" width="14" height="60" rx="7" fill={W.putih} />
      <rect x="70" y="50" width="14" height="20" rx="7" fill={W.jingga} />
      <rect x="24" y="66" width="66" height="8" rx="4" fill={W.teal} />
    </svg>
  );
}

const ILUSTRASI: Record<JenisIlustrasi, () => React.JSX.Element> = {
  beranda: Beranda,
  peserta: Peserta,
  pesanan: Pesanan,
  tagihan: Tagihan,
  verifikasi: Verifikasi,
};

export function Ilustrasi({ jenis }: { readonly jenis: JenisIlustrasi }) {
  const Gambar = ILUSTRASI[jenis];
  return <Gambar />;
}
