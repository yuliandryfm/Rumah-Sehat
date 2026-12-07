import type { ReactNode } from "react";
import { Ilustrasi, type JenisIlustrasi } from "./Ilustrasi.tsx";

/**
 * Pita kepala hero arah B "Hangat modern" untuk halaman utama setiap menu (Beranda, Pesanan, Katalog, Peserta, Grup,
 * Tagihan, Tim HR, Verifikasi): gradien mint ke peach, sudut 28, ilustrasi dekoratif di kanan. Isinya tetap
 * `PageHeader` yang sama (judul h1, kalimat, aksi), sehingga teks, urutan baca, dan perilaku tidak berubah. Halaman
 * detail dan formulir memakai `PageHeader` biasa.
 */
export function KepalaHero({ ilustrasi, children }: { readonly ilustrasi: JenisIlustrasi; readonly children: ReactNode }) {
  return (
    <div className="kp-hero" data-ilustrasi={ilustrasi}>
      <div className="kp-hero__isi">{children}</div>
      <Ilustrasi jenis={ilustrasi} />
    </div>
  );
}
