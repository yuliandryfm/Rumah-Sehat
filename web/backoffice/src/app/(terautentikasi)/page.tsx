import type { Metadata } from "next";
import { Beranda } from "../../komponen/beranda/Beranda.tsx";

export const metadata: Metadata = { title: "Beranda" };

/** Beranda staf (CR-055): angka antrean dan Keuangan dari endpoint yang sudah ada, lewat kerangka. */
export default function HalamanBeranda() {
  return <Beranda />;
}
