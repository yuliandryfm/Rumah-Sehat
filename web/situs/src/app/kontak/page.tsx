import type { Metadata } from "next";
import { BannerKeamanan } from "../../komponen/BannerKeamanan.tsx";
import { HalamanKonten } from "../../komponen/HalamanKonten.tsx";
import { ambilHalamanTayang } from "../../konten/halaman.ts";
import { ambilTeksSitus } from "../../konten/teks-situs-server.ts";

export const metadata: Metadata = { title: "Kontak" };

export default async function HalamanKontak() {
  const [konten, teks] = await Promise.all([ambilHalamanTayang("contact"), ambilTeksSitus()]);
  return (
    <>
      <HalamanKonten konten={konten} susunan="kartu" />
      <BannerKeamanan teks={teks.bannerKeamanan} />
    </>
  );
}
