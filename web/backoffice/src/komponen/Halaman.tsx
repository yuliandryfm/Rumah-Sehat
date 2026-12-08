import type { ReactNode } from "react";

/** Garis arus dekoratif di pita (jalur dari mockup arah 4 hijau). `aria-hidden`; opasitas lewat atribut SVG (CSP). */
export function Arus() {
  return (
    <svg className="bo-arus" viewBox="0 0 1440 360" preserveAspectRatio="none" aria-hidden="true" focusable="false">
      <path d="M-20 300 C 300 220, 520 330, 820 230 S 1260 120, 1460 170" opacity=".22" />
      <path d="M-20 330 C 320 260, 560 360, 860 262 S 1280 160, 1460 210" opacity=".14" />
      <path d="M-20 270 C 280 190, 500 300, 780 196 S 1240 80, 1460 128" opacity=".1" />
      <path d="M600 -10 C 760 60, 980 40, 1460 90" opacity=".12" />
    </svg>
  );
}

/** "Data diperbarui 14.20 WIB" dengan titik berdenyut (denyut mati untuk prefers-reduced-motion). */
export function DataDiperbarui({ jam }: { jam: string }) {
  return (
    <span className="bo-langsung">
      <span className="bo-titik" aria-hidden="true" />
      Data diperbarui <b>{jam}</b>
    </span>
  );
}

export interface HalamanProps {
  /** Isi `<h1>` halaman (tetap satu h1 per halaman). */
  readonly judul: ReactNode;
  readonly judulId?: string;
  /** Jejak halaman di atas judul (mis. tautan kembali ke daftar). */
  readonly remah?: ReactNode;
  /** Kalimat penjelas di bawah judul (`<p class="bo-bantu">`). */
  readonly bantu?: ReactNode;
  /** Baris tambahan di bawah judul (badge status, ringkasan pengajuan). */
  readonly sub?: ReactNode;
  /** Sisi kanan kepala: ubin angka, tombol aksi, progres. */
  readonly samping?: ReactNode;
  /** Baris di bawah kepala, masih di pita (ubin ringkasan Mutasi bank). */
  readonly bawah?: ReactNode;
  /** `kartu` (bawaan): satu lembar putih. `polos`: anak-anaknya kartu sendiri (dua kolom, Beranda). */
  readonly lembar?: "kartu" | "polos";
  readonly children?: ReactNode;
}

/**
 * Bingkai halaman Back Office arah 4 hijau (CR-055): kepala bergradien yang menyambung pita navigasi (judul, jejak,
 * penjelas, angka ringkas di pita) dan lembar kerja putih yang menumpuk 72 px di atas pita. Hanya tampilan: perilaku
 * dan panggilan API halaman tidak berubah.
 */
export function Halaman({ judul, judulId, remah, bantu, sub, samping, bawah, lembar = "kartu", children }: HalamanProps) {
  return (
    <>
      <div className="bo-kepala">
        <Arus />
        <div className="bo-kepala__isi">
          <div className="bo-kepala__teks">
            {remah === undefined ? null : <div className="bo-remah">{remah}</div>}
            <h1 {...(judulId === undefined ? {} : { id: judulId })}>{judul}</h1>
            {sub === undefined ? null : <div className="bo-kepala__sub">{sub}</div>}
            {bantu === undefined ? null : <p className="bo-bantu">{bantu}</p>}
          </div>
          {samping === undefined ? null : <div className="bo-kepala__samping">{samping}</div>}
        </div>
        {bawah === undefined ? null : <div className="bo-kepala__bawah">{bawah}</div>}
      </div>
      <div className={lembar === "polos" ? "bo-lembar bo-lembar--polos" : "bo-lembar"}>{children}</div>
    </>
  );
}

/** Ubin kaca berangka di pita. */
export function UbinKaca({ label, children, lebar }: { label: string; children: ReactNode; lebar?: boolean }) {
  return (
    <div className={lebar === true ? "bo-ubin-kaca bo-ubin-kaca--lebar" : "bo-ubin-kaca"}>
      <small>{label}</small>
      <b>{children}</b>
    </div>
  );
}
