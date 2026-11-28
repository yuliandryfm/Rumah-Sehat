import { fotoLokalDiizinkan } from "../konten/aturan-aman.ts";
import type { GambarKartu } from "../konten/struktur.ts";

/** Foto statis situs layak tampil: jalur lokal yang lolos `fotoLokalDiizinkan` dan teks alternatif terisi. */
export function fotoLayak(foto: GambarKartu | null | undefined): foto is GambarKartu {
  return foto !== null && foto !== undefined && fotoLokalDiizinkan(foto.src) && foto.alt.trim() !== "";
}

/**
 * `<img>` untuk foto statis situs (`konten/foto.ts`). Atribut width/height dari ukuran berkas dipasang supaya tata
 * letak tidak bergeser; semua foto dimuat malas kecuali `prioritas` (hero Beranda: dimuat segera). Foto yang tidak
 * layak (jalur tidak lokal, alt kosong) tidak dirender sama sekali.
 */
export function FotoStatis({ foto, prioritas = false, kelas }: { foto: GambarKartu | null | undefined; prioritas?: boolean; kelas?: string }) {
  if (!fotoLayak(foto)) return null;
  return (
    <img
      {...(kelas === undefined ? {} : { className: kelas })}
      src={foto.src}
      alt={foto.alt}
      {...(foto.lebar === undefined || foto.tinggi === undefined ? {} : { width: foto.lebar, height: foto.tinggi })}
      loading={prioritas ? "eager" : "lazy"}
      decoding="async"
      {...(prioritas ? { fetchPriority: "high" as const } : {})}
    />
  );
}
