import type { Metadata } from "next";
import { HalamanKonten } from "../../komponen/HalamanKonten.tsx";
import { FOTO, FOTO_REKANAN } from "../../konten/foto.ts";
import { ambilHalamanTayang } from "../../konten/halaman.ts";

export const metadata: Metadata = { title: "Rekanan" };

export default async function HalamanRekanan() {
  return <HalamanKonten konten={await ambilHalamanTayang("partners")} foto={{ atas: FOTO.rekananHero }} galeri={FOTO_REKANAN} />;
}
