import { notFound } from "next/navigation";
import { adalahUuid } from "@rs/konten-aman";
import { DetailPromo } from "../../../komponen/Promo.tsx";
import { ambilKlienKonten } from "../../../konten/index.ts";

/**
 * Satu promo yang sedang tayang di kanal situs (CR-058). ID bukan UUID, konten tidak tayang (draf, terjadwal,
 * berakhir, diarsipkan, terhapus, kanal aplikasi saja), atau konten bukan promo menjadi halaman tidak ditemukan
 * tanpa membedakan sebabnya (US-1801 AC3).
 */
export default async function HalamanDetailPromo({ params }: { params: Promise<{ id: string }> }) {
  const { id } = await params;
  if (!adalahUuid(id)) notFound();
  const promo = await ambilKlienKonten().ambilItem(id);
  if (promo?.content_type !== "promo") notFound();
  return <DetailPromo promo={promo} />;
}
