import type { Metadata } from "next";
import { DaftarKewajibanRekanan } from "../../../komponen/tindak-lanjut-refund/DaftarKewajibanRekanan.tsx";
import { LayarBukanKeuangan } from "../../../komponen/tindak-lanjut-refund/LayarBukanKeuangan.tsx";
import { profilSesi } from "../../../lib/server/profil.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";
import { bolehKeuangan } from "../../../lib/tindak-lanjut-refund/akses.ts";

export const metadata: Metadata = { title: "Kewajiban rekanan" };

/**
 * Kewajiban pengembalian rekanan atas refund pasien (TD-2060). Sub-peran dari profil `GET /backoffice/v1/me` (token di
 * server): selain Keuangan tidak menerima layar data. Otorisasi tetap di API Rust.
 */
export default async function HalamanKewajibanRekanan() {
  const { csrfToken, sesi } = await wajibSesi();
  const profil = await profilSesi(sesi);
  if (!bolehKeuangan(profil)) return <LayarBukanKeuangan judul="Kewajiban rekanan" />;
  return <DaftarKewajibanRekanan csrfToken={csrfToken} />;
}
