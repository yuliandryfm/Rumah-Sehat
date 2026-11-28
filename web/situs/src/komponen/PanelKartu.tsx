import type { KartuLayanan } from "../konten/struktur.ts";
import { FotoStatis, fotoLayak } from "./FotoStatis.tsx";
import { IkonLingkar } from "./Ikon.tsx";

/**
 * Panel gambar kartu layanan (Beranda dan Layanan): `<img>` bila kartu punya `gambar` dengan jalur lokal yang
 * lolos `fotoLokalDiizinkan` (TD-69); selain itu ilustrasi ikon dekoratif. Slot terisi lewat `konten/foto.ts`.
 */
export function PanelKartu({ kartu }: { kartu: Pick<KartuLayanan, "ikon" | "gambar"> }) {
  if (!fotoLayak(kartu.gambar)) return <IkonLingkar nama={kartu.ikon} />;
  return (
    <span className="situs-layanan__foto">
      <FotoStatis foto={kartu.gambar} />
    </span>
  );
}
