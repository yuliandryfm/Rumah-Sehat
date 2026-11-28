import type { TeksSitus } from "../konten/teks-situs.ts";
import { TautanToko } from "./TautanToko.tsx";
import { VarianBand } from "./VarianBand.tsx";

/**
 * Pita ajakan unduh di akhir isi setiap halaman (CR-042, desain Stitch "App Download CTA Band"). Tautan toko memakai
 * logika CR-038 (alamat dari env, jatuh ke halaman Unduh aplikasi bila belum diatur) dan dirender di server;
 * teks per halaman dipilih oleh `VarianBand` (KEPUTUSAN-491) dari teks CMS yang diteruskan tata letak (CR-043;
 * tanpa properti dipakai teks bawaan).
 */
export function BandUnduh({ teks }: { teks?: TeksSitus["band"] }) {
  return (
    <VarianBand {...(teks === undefined ? {} : { teks })}>
      <TautanToko varian="band" />
    </VarianBand>
  );
}
