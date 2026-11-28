import type { Metadata } from "next";
import { HalamanLayanan } from "../../komponen/Layanan.tsx";
import { ambilHalamanTayang } from "../../konten/halaman.ts";
import { ambilTeksSitus } from "../../konten/teks-situs-server.ts";

export const metadata: Metadata = { title: "Layanan" };

export default async function HalamanLayananRute() {
  const [konten, teks] = await Promise.all([ambilHalamanTayang("services"), ambilTeksSitus()]);
  return <HalamanLayanan konten={konten} tab={teks.tab} />;
}
