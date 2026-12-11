import { Beranda } from "../komponen/Beranda.tsx";
import { BATAS_PROMO_BERANDA } from "../komponen/Promo.tsx";
import { ambilKlienKonten } from "../konten/index.ts";
import { ambilTeksSitus } from "../konten/teks-situs-server.ts";

export default async function HalamanBeranda() {
  // Galat (KontenTidakTersedia atau lainnya) ditangkap `error.tsx`: halaman galat umum, tanpa rincian.
  const klien = ambilKlienKonten();
  const [beranda, layanan, untukPerusahaan, artikel, promo, teks] = await Promise.all([
    klien.ambilHalaman("home"),
    klien.ambilHalaman("services"),
    klien.ambilHalaman("for_business"),
    klien.daftar({ jenis: "article", batas: 3 }),
    klien.daftar({ jenis: "promo", batas: BATAS_PROMO_BERANDA }),
    ambilTeksSitus(),
  ]);
  return <Beranda data={{ beranda, layanan, untukPerusahaan, artikelTerbaru: artikel.item, promoTerbaru: promo.item, teks }} />;
}
