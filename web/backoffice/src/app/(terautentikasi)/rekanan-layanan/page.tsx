import type { Metadata } from "next";
import { PanelLayananRekanan } from "../../../komponen/katalog/PanelLayananRekanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Layanan dan harga rekanan" };

/** Layanan dan harga rekanan saat onboarding (KEPUTUSAN-547). Tautan menu ditambahkan orkestrator saat merge. */
export default async function HalamanLayananRekanan() {
  const { csrfToken } = await wajibSesi();
  return <PanelLayananRekanan csrfToken={csrfToken} />;
}
