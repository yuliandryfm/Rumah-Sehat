import { AntreanPemulihan } from "../../../komponen/pemulihan/AntreanPemulihan.tsx";
import { profilSesi } from "../../../lib/server/profil.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";

/**
 * Antrean pemulihan akses HR (A32-T15 P8a; ADR-032 butir 7.3). Sub-peran dari profil `GET /backoffice/v1/me`
 * (token di server) menentukan tab bawaan dan aksi yang ditawarkan (K-13, K-14); otorisasi tetap di API Rust.
 */
export default async function HalamanPemulihanAkses() {
  const { csrfToken, sesi } = await wajibSesi();
  const profil = await profilSesi(sesi);
  return <AntreanPemulihan csrfToken={csrfToken} subPeran={profil?.subPeran ?? []} />;
}
