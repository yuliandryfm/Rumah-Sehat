import type { Metadata } from "next";
import { PanelLayananRekanan } from "../../../komponen/katalog/PanelLayananRekanan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Layanan dan harga rekanan" };

/** Layanan dan harga rekanan saat onboarding (KEPUTUSAN-547). Menu "Layanan dan harga rekanan" untuk Super Admin (TD-758, KEPUTUSAN-578). */
export default async function HalamanLayananRekanan() {
  const { csrfToken } = await wajibSesi();
  return <PanelLayananRekanan csrfToken={csrfToken} />;
}
