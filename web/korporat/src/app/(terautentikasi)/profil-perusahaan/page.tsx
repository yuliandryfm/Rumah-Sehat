import type { Metadata } from "next";
import { ProfilPerusahaan } from "../../../komponen/profil/ProfilPerusahaan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export const metadata: Metadata = { title: "Profil perusahaan" };

/** Profil perusahaan, hanya baca (CR-054 paket 1). Juga untuk perusahaan yang menunggu verifikasi atau ditolak. */
export default async function HalamanProfilPerusahaan() {
  const { csrfToken } = await wajibSesi();
  return <ProfilPerusahaan csrfToken={csrfToken} />;
}
