import type { Metadata } from "next";
import { adalahUuid } from "@rs/konten-aman";
import { BATAS_PROMO_DAFTAR, DaftarPromo } from "../../komponen/Promo.tsx";
import { ambilKlienKonten } from "../../konten/index.ts";

export const metadata: Metadata = { title: "Promo" };

/** Daftar promo kanal situs yang sedang tayang (CR-058); `?kursor=` hanya diteruskan bila berbentuk UUID. */
export default async function HalamanPromo({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  const { kursor } = await searchParams;
  const daftar = await ambilKlienKonten().daftar({
    jenis: "promo",
    batas: BATAS_PROMO_DAFTAR,
    ...(typeof kursor === "string" && adalahUuid(kursor) ? { kursor } : {}),
  });
  return <DaftarPromo promo={daftar.item} kursorBerikut={daftar.kursorBerikut} />;
}
