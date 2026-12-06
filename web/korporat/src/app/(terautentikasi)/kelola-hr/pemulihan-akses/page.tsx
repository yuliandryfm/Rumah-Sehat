import type { Metadata } from "next";
import { HalamanPemulihan } from "../../../../komponen/pemulihan/HalamanPemulihan.tsx";
import { wajibSesiDenganSubjek } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Permintaan pemulihan rekan" };

/**
 * Permintaan pemulihan rekan (A32-T15 P7a/P7b, rancangan K-01, wireframe K02-4; ADR-032 7.3 J1). Menu aktif tetap
 * Tim HR (rute di bawah `/kelola-hr`). Hash subjek sesi dihitung di server untuk mengikat niat jawaban rekan (C-3).
 */
export default async function HalamanPemulihanAkses() {
  const { csrfToken, subjek } = await wajibSesiDenganSubjek();
  return <HalamanPemulihan csrfToken={csrfToken} subjek={subjek} />;
}
