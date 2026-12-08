import type { Metadata } from "next";
import { ImporPeserta } from "../../../../komponen/peserta/ImporPeserta.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Impor peserta" };

/** Impor peserta dari berkas CSV (CR-051 P5, US-1907; KR-30-KR-32). */
export default async function HalamanImporPeserta() {
  const { csrfToken } = await wajibSesi();
  return <ImporPeserta csrfToken={csrfToken} />;
}
