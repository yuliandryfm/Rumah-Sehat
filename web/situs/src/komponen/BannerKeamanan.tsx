import { TEKS_BAWAAN, type TeksBand } from "../konten/teks-situs.ts";
import { Ikon } from "./Ikon.tsx";

/**
 * Banner peringatan keamanan akun di halaman Kontak (desain Stitch `kontak_ruang_sehat`, KEPUTUSAN-492): kartu gelap
 * bersudut 28 dengan ikon perisai. Teks dari CMS (CR-043, slot `security_banner`) dengan bawaan teks mockup yang
 * disetujui user (peringatan umum agar tidak membagikan password, OTP, atau nomor kartu; selaras ADR-005). Catatan
 * alamat surel contoh pada desain tidak dipakai (situs tidak memuat alamat contoh). Teks polos, dirender sebagai teks.
 */
export function BannerKeamanan({ teks = TEKS_BAWAAN.bannerKeamanan }: { teks?: TeksBand }) {
  return (
    <section className="situs-sec situs-sec--rapat" aria-labelledby="banner-keamanan-judul">
      <div className="situs-wadah">
        <div className="situs-banner-gelap">
          <span className="situs-banner-gelap__ikon" aria-hidden="true">
            <Ikon nama="perisai" />
          </span>
          <div className="situs-banner-gelap__teks">
            <h2 id="banner-keamanan-judul">{teks.judul}</h2>
            <p>{teks.isi}</p>
          </div>
        </div>
      </div>
    </section>
  );
}
