import type { Metadata } from "next";
import { TambahPeserta } from "../../../../komponen/peserta/TambahPeserta.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Tambah peserta" };

/** Tambah peserta (CR-051 P2, US-1918 AC3-AC6, AC13). */
export default async function HalamanTambahPeserta() {
  const { csrfToken } = await wajibSesi();
  return <TambahPeserta csrfToken={csrfToken} />;
}
